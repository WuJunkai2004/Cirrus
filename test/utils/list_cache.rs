use super::*;
use cloud139::EntryKind;

fn item(name: &str) -> Entry {
    Entry::new("t", name, EntryKind::File)
}

fn names_of(items: &[Entry]) -> Vec<&str> {
    items.iter().map(|item| item.name.as_str()).collect()
}

#[test]
fn hide_filters_names_until_expiry() {
    let cache = ListCache::new();
    cache.hide("/a", &["gone.txt"]);
    let items = Arc::new(vec![item("gone.txt"), item("keep.txt")]);
    let now = Instant::now();

    // 期限内：登记的名字被滤掉，其余照常；未登记墓碑的目录不受影响。
    let filtered = cache.filter_at("/a", Arc::clone(&items), now);
    assert_eq!(names_of(&filtered), ["keep.txt"]);
    let untouched = cache.filter_at("/b", Arc::clone(&items), now);
    assert_eq!(names_of(&untouched), ["gone.txt", "keep.txt"]);

    // 过期后不再过滤（过期墓碑顺带清除）。
    let later = cache.filter_at("/a", Arc::clone(&items), now + TOMBSTONE_TTL);
    assert_eq!(names_of(&later), ["gone.txt", "keep.txt"]);
}

#[test]
fn hide_renews_and_unhide_restores() {
    let cache = ListCache::new();
    cache.hide("/a", &["x"]);
    cache.hide("/a", &["x"]); // 同名续期：仍只滤这一个名字。
    let items = Arc::new(vec![item("x")]);
    assert!(cache.filter_tombstones("/a", Arc::clone(&items)).is_empty());

    cache.unhide("/a", &["x"]);
    assert_eq!(names_of(&cache.filter_tombstones("/a", items)), ["x"]);
    // 解除后墓碑目录一并回收，重复解除无害。
    cache.unhide("/a", &["x"]);
}

#[test]
fn unhide_tree_covers_descendants_only() {
    let cache = ListCache::new();
    cache.hide("/a", &["x"]);
    cache.hide("/a/b", &["y"]);
    cache.hide("/ab", &["z"]);
    let items = Arc::new(vec![item("x"), item("y"), item("z")]);

    // 登记后各目录滤掉自己的名字。
    assert_eq!(
        names_of(&cache.filter_tombstones("/a", Arc::clone(&items))),
        ["y", "z"]
    );
    assert_eq!(
        names_of(&cache.filter_tombstones("/a/b", Arc::clone(&items))),
        ["x", "z"]
    );
    assert_eq!(
        names_of(&cache.filter_tombstones("/ab", Arc::clone(&items))),
        ["x", "y"]
    );

    // 解除 /a 及其后代；前缀按「键 + /」匹配，不误伤兄弟目录 /ab。
    cache.unhide_tree("/a");
    assert_eq!(
        names_of(&cache.filter_tombstones("/a", Arc::clone(&items))),
        ["x", "y", "z"]
    );
    assert_eq!(
        names_of(&cache.filter_tombstones("/a/b", Arc::clone(&items))),
        ["x", "y", "z"]
    );
    assert_eq!(
        names_of(&cache.filter_tombstones("/ab", Arc::clone(&items))),
        ["x", "y"]
    );
}

#[test]
fn invalidate_keeps_tombstones_but_clear_drops_them() {
    let cache = ListCache::new();
    cache.hide("/a", &["x"]);
    let items = Arc::new(vec![item("x")]);

    // 失效只丢缓存列表，墓碑仍在生效。
    cache.invalidate(&["/a"]);
    assert!(cache.filter_tombstones("/a", Arc::clone(&items)).is_empty());

    // 整体清空连墓碑一起清（同步任务完成后的终点状态）。
    cache.clear();
    assert_eq!(names_of(&cache.filter_tombstones("/a", items)), ["x"]);
}

#[test]
fn filter_applies_to_cache_hit_and_fresh_fetch_alike() {
    let cache = ListCache::new();
    cache.hide("/a", &["old.txt"]);

    // 缓存命中路径：条目来自 get() 返回的共享 Arc。
    cache.insert("/a", vec![item("old.txt"), item("new.txt")]);
    let hit = cache.get("/a").expect("应命中缓存");
    let hit = cache.filter_tombstones("/a", hit);
    assert_eq!(names_of(&hit), ["new.txt"]);

    // 新拉取路径：条目不经过缓存，直接过滤。
    let fresh = Arc::new(vec![item("old.txt"), item("new.txt")]);
    let fresh = cache.filter_tombstones("/a", fresh);
    assert_eq!(names_of(&fresh), ["new.txt"]);
}
