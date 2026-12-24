//! 接口契约的汇总与 schema 落盘（**只在测试里编译**，见 `api/mod.rs`）。
//!
//! 各 handler 模块在自己的 `collect_contract` 里登记进契约的类型
//! （带 `schemars::JsonSchema` 的结构体 / 枚举，连同它服务的路由），这里把它们
//! 汇总成一份 JSON Schema 写到 `frontend/src/api/contract.schema.json`；前端由
//! `frontend/scripts/gen-api.mjs` 转成 `contract.generated.ts`。文档里除
//! `$schema` / `$defs` 外还有 `x-cirrus-routes`（「路由 → 类型」表，后续给
//! 前端 mock 按路由自动校验响应用）与 `x-cirrus-error`（错误体的类型名）。
//!
//! 两条硬规矩（改动前先想清楚）：
//! - **字段上不要加任何 `#[schemars(...)]` 属性**。可空字段的可空性由
//!   [`Contract::build`] 的后处理统一表达：只作为响应出现的类型，把「不在
//!   `required` 里且可为 null」的字段补进 `required`（TS 生成必填可空
//!   `x: T | null`，与「响应恒发这个键」一致）；作为请求出现过的类型不动
//!   （`x?: T | null`，与 serde 的接受范围一致）。实测 `#[schemars(required)]`
//!   会让 `Option<T>` 丢掉可空性，生成的类型是错的。
//! - **不要开 `schemars/preserve_order`**：它会全局打开
//!   `serde_json/preserve_order`，改变整个程序的 JSON 键序。键序稳定靠
//!   `BTreeMap` 保证（`x-cirrus-routes` 按路径排序），不同机器生成的文件
//!   逐字节一致。

use std::collections::{BTreeMap, HashSet};

use schemars::JsonSchema;
use serde_json::{Value, json};

use super::sync_tasks::handlers as sync_tasks_handlers;
use crate::schema::base as dto;

/// 一个类型在契约里的出现方向。
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Direction {
    /// 只作为响应出现：可空字段进 `required`。
    Response,
    /// 只作为请求出现：可空字段保持可省略。
    Request,
    /// 既是请求又是响应：保持原样（安全的超集）。
    Both,
}

impl Direction {
    fn merge(self, other: Direction) -> Direction {
        if self == other { self } else { Direction::Both }
    }
}

struct Entry {
    schema: Value,
    direction: Direction,
}

/// 一条「路由 → 类型」的登记（一个字符串只写一个方法，同类型服务多条路由
/// 就登记多次：类型定义去重、路由累加）。
struct RouteEntry {
    method: String,
    path: String,
    /// `req` = 请求体；`res` = 响应体。
    dir: &'static str,
    type_name: String,
}

/// 契约的汇总器：`response::<T>(route)` / `request::<T>(route)` 逐个登记，
/// [`Contract::build`] 产出最终的 JSON Schema 文档。
#[derive(Default)]
pub(crate) struct Contract {
    entries: BTreeMap<String, Entry>,
    routes: Vec<RouteEntry>,
    /// 错误体的类型名（任何接口都可能回错误体，不按路由登记）。
    error_type: Option<String>,
}

impl Contract {
    /// 登记一个只作为响应出现的类型，连同它服务的路由
    /// （形如 `"GET /api/files/list"`，路径用 axum 的写法）。
    /// 它引用的嵌套类型一并进总表，沿用同一方向。
    pub(crate) fn response<T: JsonSchema>(&mut self, route: &str) {
        self.add::<T>(Direction::Response);
        let (method, path) = parse_route(route);
        self.add_route(method, path, "res", &T::schema_name());
    }

    /// 登记一个只作为请求出现的类型，连同它服务的路由。它引用的嵌套类型
    /// 一并进总表，沿用同一方向。
    pub(crate) fn request<T: JsonSchema>(&mut self, route: &str) {
        self.add::<T>(Direction::Request);
        let (method, path) = parse_route(route);
        self.add_route(method, path, "req", &T::schema_name());
    }

    /// 登记错误体类型（`IntoResponse` 统一渲染的 `{code, message}`）：不按
    /// 路由登记，[`Contract::build`] 把它记成顶层的 `x-cirrus-error`。
    pub(crate) fn error_body<T: JsonSchema>(&mut self) {
        self.add::<T>(Direction::Response);
        let name = T::schema_name().to_string();
        let previous = self.error_type.replace(name.clone());
        assert!(
            previous.is_none() || previous.as_deref() == Some(name.as_str()),
            "错误体类型登记了两次且不同：{previous:?} 与 {name}"
        );
    }

    fn add<T: JsonSchema>(&mut self, direction: Direction) {
        let mut root = serde_json::to_value(schemars::schema_for!(T)).expect("schema 生成失败");
        let defs = match root.as_object_mut() {
            Some(obj) => obj
                .remove("$defs")
                .and_then(|defs| defs.as_object().cloned())
                .unwrap_or_default(),
            None => return,
        };
        // `schema_for!` 的顶层 `$schema` 对汇总无用（总表有自己的）。
        if let Some(obj) = root.as_object_mut() {
            obj.remove("$schema");
        }
        // 先并被引用的类型，再放 T 自己（键用 `schema_name`，与 `$defs` 的键一致）。
        for (name, schema) in defs {
            self.insert(name, schema, direction);
        }
        self.insert(T::schema_name().to_string(), root, direction);
    }

    /// 并入一个定义。同名再出现时：两边去掉 `title` 后必须相等（否则说明两个
    /// 不同的类型重名），方向合并、schema 保留先出现的那份。
    fn insert(&mut self, name: String, mut schema: Value, direction: Direction) {
        strip_formats(&mut schema);
        match self.entries.get_mut(&name) {
            None => {
                self.entries.insert(name, Entry { schema, direction });
            }
            Some(entry) => {
                let mut old = entry.schema.clone();
                strip_title(&mut old);
                strip_title(&mut schema);
                assert_eq!(
                    old, schema,
                    "接口契约里有同名不同定义的类型：{name}（两个不同的类型重名了）"
                );
                entry.direction = entry.direction.merge(direction);
            }
        }
    }

    /// 登记一条路由。同一条 `(path, method, dir)` 登记了不同类型 = 有矛盾，
    /// panic；完全相同的登记（同路由同类型）去重。
    fn add_route(&mut self, method: &str, path: &str, dir: &'static str, type_name: &str) {
        let existing = self
            .routes
            .iter()
            .find(|route| route.method == method && route.path == path && route.dir == dir);
        if let Some(existing) = existing {
            assert!(
                existing.type_name == type_name,
                "路由 {method} {path} 的{}体登记了两个不同的类型：{} 与 {type_name}",
                if dir == "req" { "请求" } else { "应答" },
                existing.type_name
            );
            return;
        }
        self.routes.push(RouteEntry {
            method: method.to_string(),
            path: path.to_string(),
            dir,
            type_name: type_name.to_string(),
        });
    }

    /// 产出最终的契约文档：`$schema` / `$defs` / `x-cirrus-routes` /（有登记时）
    /// `x-cirrus-error`。
    pub(crate) fn build(&self) -> Value {
        // $ref 解析对着未经后处理的原始定义做（后处理只加 required，不影响可空性）。
        let raw_defs: BTreeMap<String, Value> = self
            .entries
            .iter()
            .map(|(name, entry)| (name.clone(), entry.schema.clone()))
            .collect();
        let mut defs = BTreeMap::new();
        for (name, entry) in &self.entries {
            let mut schema = entry.schema.clone();
            // 只作为响应出现的类型：可空字段补进 required（响应恒发这个键，值可能为 null）。
            if entry.direction == Direction::Response {
                require_nullable_fields(&mut schema, &raw_defs);
            }
            defs.insert(name.clone(), schema);
        }
        // 路由表按 (path, method, dir) 排序，保证不同机器生成的文件逐字节一致。
        let mut routes: Vec<&RouteEntry> = self.routes.iter().collect();
        routes.sort_by(|a, b| {
            (&a.path, a.method.as_str(), a.dir).cmp(&(&b.path, b.method.as_str(), b.dir))
        });
        let mut doc = serde_json::Map::new();
        doc.insert(
            "$schema".to_string(),
            json!("https://json-schema.org/draft/2020-12/schema"),
        );
        doc.insert(
            "$defs".to_string(),
            Value::Object(defs.into_iter().collect()),
        );
        doc.insert(
            "x-cirrus-routes".to_string(),
            Value::Array(
                routes
                    .iter()
                    .map(|route| {
                        json!({
                            "method": route.method,
                            "path": route.path,
                            "dir": route.dir,
                            "type": route.type_name,
                        })
                    })
                    .collect(),
            ),
        );
        if let Some(error) = &self.error_type {
            doc.insert("x-cirrus-error".to_string(), json!(error));
        }
        Value::Object(doc)
    }
}

/// 汇总全部模块的登记。
pub(crate) fn collect() -> Contract {
    let mut c = Contract::default();
    // schema::base 的共用形态：ErrorBody 不按路由登记（任何接口都可能回错误体，
    // build 里记成顶层的 x-cirrus-error）。带路由的登记都跟着各自的 handler 模块走。
    c.error_body::<dto::ErrorBody>();
    super::files::collect_contract(&mut c);
    super::gallery::collect_contract(&mut c);
    super::auth::collect_contract(&mut c);
    super::accounts::collect_contract(&mut c);
    super::remote::collect_contract(&mut c);
    super::webdav::collect_contract(&mut c);
    super::sync::collect_contract(&mut c);
    super::upload::collect_contract(&mut c);
    super::downloads::collect_contract(&mut c);
    super::dialog::collect_contract(&mut c);
    super::transfers::collect_contract(&mut c);
    super::recycle::collect_contract(&mut c);
    super::system::collect_contract(&mut c);
    sync_tasks_handlers::collect_contract(&mut c);
    c
}

/// 解析登记用的路由字符串（`"METHOD /api/..."`）：方法大写且在允许列表里、
/// 路径以 `/api/` 开头且不含空白；不对就 panic 并指出是哪一条。
fn parse_route(route: &str) -> (&str, &str) {
    const METHODS: [&str; 7] = ["GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS"];
    let (method, path) = route.split_once(' ').unwrap_or_else(|| {
        panic!("契约登记的路由 `{route}` 形状不对：应为 `方法 /api/路径`（方法大写、一个空格）")
    });
    assert!(
        METHODS.contains(&method),
        "契约登记的路由 `{route}`：方法 `{method}` 不在 GET / POST / PUT / DELETE / PATCH / HEAD / OPTIONS 里"
    );
    assert!(
        path.starts_with("/api/"),
        "契约登记的路由 `{route}`：路径应以 /api/ 开头"
    );
    assert!(
        !path.chars().any(|ch| ch.is_whitespace()),
        "契约登记的路由 `{route}`：路径不含空白"
    );
    (method, path)
}

/// 把 schema 里所有 `format` 键删掉：`"format": "int64" / "date-time"` 之类
/// 会让 Ajv 报 unknown format，TS 生成用不到它。
fn strip_formats(value: &mut Value) {
    match value {
        Value::Object(map) => {
            map.remove("format");
            for child in map.values_mut() {
                strip_formats(child);
            }
        }
        Value::Array(items) => {
            for item in items {
                strip_formats(item);
            }
        }
        _ => {}
    }
}

fn strip_title(value: &mut Value) {
    if let Some(obj) = value.as_object_mut() {
        obj.remove("title");
    }
}

/// 「可为 null」判定：`type` 数组含 `"null"`，或 `anyOf` / `oneOf` 分支里有
/// 可为 null 的，或 `$ref` 指到的定义可为 null（带防环的 visited 集合）。
fn is_nullable(schema: &Value, defs: &BTreeMap<String, Value>) -> bool {
    is_nullable_at(schema, defs, &mut HashSet::new())
}

fn is_nullable_at(
    schema: &Value,
    defs: &BTreeMap<String, Value>,
    seen: &mut HashSet<String>,
) -> bool {
    let Some(obj) = schema.as_object() else {
        return false;
    };
    match obj.get("type") {
        Some(Value::String(t)) if t == "null" => return true,
        Some(Value::Array(items)) if items.iter().any(|t| t.as_str() == Some("null")) => {
            return true;
        }
        _ => {}
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(Value::Array(branches)) = obj.get(key)
            && branches.iter().any(|b| is_nullable_at(b, defs, seen))
        {
            return true;
        }
    }
    if let Some(Value::Array(branches)) = obj.get("allOf")
        && !branches.is_empty()
        && branches.iter().all(|b| is_nullable_at(b, defs, seen))
    {
        return true;
    }
    if let Some(reference) = obj.get("$ref").and_then(|v| v.as_str())
        && let Some(name) = reference.rsplit('/').next()
        && seen.insert(name.to_string())
        && let Some(target) = defs.get(name)
    {
        return is_nullable_at(target, defs, seen);
    }
    false
}

/// 把「不在 `required` 里且可为 null」的字段补进 `required`。
fn require_nullable_fields(schema: &mut Value, defs: &BTreeMap<String, Value>) {
    let Some(props) = schema.get("properties").and_then(|p| p.as_object()) else {
        return;
    };
    let required_now: Option<Vec<&str>> = schema
        .get("required")
        .and_then(|r| r.as_array())
        .map(|list| list.iter().filter_map(Value::as_str).collect());
    let to_require: Vec<String> = props
        .iter()
        .filter(|(name, prop)| match &required_now {
            Some(list) => !list.contains(&name.as_str()) && is_nullable(prop, defs),
            // 没有 required 的对象：所有可空字段都要补。
            None => is_nullable(prop, defs),
        })
        .map(|(name, _)| name.clone())
        .collect();
    if to_require.is_empty() {
        return;
    }
    let obj = schema.as_object_mut().expect("properties 存在则必为对象");
    let required = obj
        .entry("required".to_string())
        .or_insert_with(|| Value::Array(Vec::new()));
    let list = required.as_array_mut().expect("required 应为数组");
    for name in to_require {
        list.push(Value::String(name));
    }
}

/// 契约 schema 的落盘位置（仓库内的 `frontend/src/api/contract.schema.json`）。
fn schema_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("frontend/src/api/contract.schema.json")
}

/// 契约文档的文本形态（与写盘内容逐字节一致）。
fn schema_text() -> String {
    let mut text = serde_json::to_string_pretty(&collect().build()).expect("契约文档序列化失败");
    text.push('\n');
    text
}

/// 锁定落盘的 schema 与代码里的契约一致：改了进契约的类型而忘了重新生成时，
/// 这条测试失败。`CIRRUS_UPDATE_CONTRACT` 设了任意值时改为写盘（
/// `npm --prefix frontend run gen:api` 的 Rust 半场就是这么完成的）。
#[test]
fn schema_file_is_up_to_date() {
    let text = schema_text();
    let path = schema_path();
    // 设了非空的 CIRRUS_UPDATE_CONTRACT 才写盘（空值不算，防误触发）。
    if std::env::var_os("CIRRUS_UPDATE_CONTRACT").is_some_and(|v| !v.is_empty()) {
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).expect("创建契约目录失败");
        }
        std::fs::write(&path, &text).expect("写契约 schema 失败");
        return;
    }
    let existing = std::fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "读不到契约 schema {}（{e}）；运行 `npm --prefix frontend run gen:api` 重新生成",
            path.display()
        )
    });
    // 比对忽略换行符：开发机的 git 若开着 autocrlf，检出的文件会是 CRLF，内容没变不该报失败。
    if existing.replace("\r\n", "\n") != text {
        panic!(
            "contract.schema.json 与当前契约不一致（改了进契约的类型但没重新生成）：运行 `npm --prefix frontend run gen:api` 重新生成"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(serde::Serialize, JsonSchema)]
    struct RespSample {
        must: String,
        maybe: Option<String>,
        count: Option<i64>,
    }

    #[derive(serde::Serialize, JsonSchema)]
    struct ReqSample {
        must: String,
        maybe: Option<String>,
        count: Option<i64>,
    }

    #[derive(serde::Serialize, JsonSchema)]
    struct BothSample {
        must: String,
        maybe: Option<String>,
        count: Option<i64>,
    }

    /// ① 同名不同定义：panic（说明两个不同的类型重名了）。
    #[test]
    #[should_panic(expected = "同名不同定义")]
    fn same_name_different_definition_panics() {
        let mut c = Contract::default();
        c.response::<DupA>("GET /api/dup/a");
        c.response::<DupB>("GET /api/dup/b");
    }

    mod dup_a {
        use schemars::JsonSchema;

        #[derive(serde::Serialize, JsonSchema)]
        pub struct Dup {
            pub x: String,
        }
    }

    mod dup_b {
        use schemars::JsonSchema;

        #[derive(serde::Serialize, JsonSchema)]
        pub struct Dup {
            pub y: u32,
        }
    }

    use dup_a::Dup as DupA;
    use dup_b::Dup as DupB;

    /// ② 只作为响应的类型：可空字段进 `required`；请求 / 双向的不进；
    /// `format` 键全部被删掉。
    #[test]
    fn nullable_fields_only_required_for_responses_and_formats_stripped() {
        let mut c = Contract::default();
        c.response::<RespSample>("GET /api/sample/resp");
        c.request::<ReqSample>("POST /api/sample/req");
        c.response::<BothSample>("PUT /api/sample/both");
        c.request::<BothSample>("PUT /api/sample/both");
        let doc = c.build();

        // 三个同名不同向的类型都在总表里。
        let defs = doc.get("$defs").and_then(|d| d.as_object()).unwrap();
        assert_eq!(
            defs.len(),
            3,
            "实际键：{:?}",
            defs.keys().collect::<Vec<_>>()
        );

        let required = |name: &str| -> Vec<String> {
            defs[name]
                .get("required")
                .and_then(|r| r.as_array())
                .map(|list| {
                    list.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default()
        };
        // 响应：可空字段补进了 required（必填可空）。顺序 = required 初值（声明序）
        // 之后按 properties 键序追加，跨机器稳定。
        assert_eq!(required("RespSample"), ["must", "count", "maybe"]);
        // 请求：可空字段保持可省略。
        assert_eq!(required("ReqSample"), ["must"]);
        // 双向：保持原样（安全的超集）。
        assert_eq!(required("BothSample"), ["must"]);

        // i64 的 `"format": "int64"` 被删掉。
        assert!(!doc.to_string().contains("\"format\""), "实际文档：{doc}");
        // RespSample 的 count 仍是可空整数。
        let count = &defs["RespSample"]["properties"]["count"];
        assert_eq!(
            count,
            &json!({"type": ["integer", "null"]}),
            "实际：{count}"
        );
    }

    /// ③ 路由字符串必须能解析：方法不在允许列表里 → panic。
    #[test]
    #[should_panic(expected = "PUTX /api/sample")]
    fn route_with_unknown_method_panics() {
        let mut c = Contract::default();
        c.response::<RespSample>("PUTX /api/sample");
    }

    /// ③ 路径不以 `/api/` 开头 → panic。
    #[test]
    #[should_panic(expected = "GET /files/list")]
    fn route_path_must_start_with_api() {
        let mut c = Contract::default();
        c.response::<RespSample>("GET /files/list");
    }

    /// ③ 路径含空白 → panic。
    #[test]
    #[should_panic(expected = "GET /api/sample /x")]
    fn route_path_must_not_contain_whitespace() {
        let mut c = Contract::default();
        c.response::<RespSample>("GET /api/sample /x");
    }

    /// ④ 路由表按 (path, method, dir) 排序；每条的 type 都在 $defs 里；
    /// 同类型服务多条路由时路由累加；错误体记成顶层的 x-cirrus-error。
    #[test]
    fn routes_sorted_types_resolved_error_type_recorded() {
        let mut c = Contract::default();
        c.error_body::<dto::ErrorBody>();
        c.response::<RespSample>("POST /api/zeta");
        c.request::<ReqSample>("POST /api/zeta");
        // 同类型多条路由：类型定义去重，路由累加。
        c.response::<RespSample>("GET /api/alpha");
        c.response::<RespSample>("GET /api/alpha");
        let doc = c.build();

        let routes = doc
            .get("x-cirrus-routes")
            .and_then(|r| r.as_array())
            .unwrap();
        let keys: Vec<(String, String, String)> = routes
            .iter()
            .map(|route| {
                (
                    route["path"].as_str().unwrap().to_string(),
                    route["method"].as_str().unwrap().to_string(),
                    route["dir"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let mut sorted = keys.clone();
        sorted.sort();
        assert_eq!(
            keys, sorted,
            "路由表应按 (path, method, dir) 排序：{keys:?}"
        );

        let defs = doc.get("$defs").and_then(|d| d.as_object()).unwrap();
        for route in routes {
            let type_name = route["type"].as_str().unwrap();
            assert!(
                defs.contains_key(type_name),
                "路由条目的类型 {type_name} 不在 $defs 里"
            );
        }
        // GET /api/alpha 与 POST /api/zeta（res）都指向 RespSample，且只登记一次重复的。
        assert_eq!(routes.len(), 3, "实际路由表：{routes:?}");
        assert!(routes.iter().any(|route| route["method"] == "GET"
            && route["path"] == "/api/alpha"
            && route["dir"] == "res"
            && route["type"] == "RespSample"));
        // 错误体：不进路由表，记成顶层的 x-cirrus-error。
        assert_eq!(doc.get("x-cirrus-error"), Some(&json!("ErrorBody")));
    }
}
