use super::*;

fn parse(args: &[&str]) -> CliArgs {
    CliArgs::parse(args.iter().map(|s| s.to_string()))
}

#[test]
fn parses_flags() {
    assert_eq!(parse(&[]), CliArgs::default());
    assert!(parse(&["--open"]).open);
    assert!(parse(&["--hidden"]).hidden);
    assert!(parse(&["--quit"]).quit);
    let both = parse(&["--hidden", "--open"]);
    assert!(both.open && both.hidden);
}

#[test]
fn ignores_unknown_and_positional_arguments() {
    let args = parse(&["--wat", "--open", "extra"]);
    assert!(args.open && !args.hidden && !args.quit);
}

// ---- 测试钩子：CIRRUS_NO_PUBLIC_LISTEN ----

/// 钩子只收紧不放松：未设时监听地址原样；设了之后无论请求什么都回环。
#[test]
fn effective_listen_host_hook_only_tightens() {
    let loopback = IpAddr::from(Ipv4Addr::LOCALHOST);
    let unspecified = IpAddr::from(Ipv4Addr::UNSPECIFIED);
    // 未设钩子：两种地址都原样。
    assert_eq!(effective_listen_host(loopback, false), loopback);
    assert_eq!(effective_listen_host(unspecified, false), unspecified);
    // 设了钩子：无论请求什么都回 127.0.0.1。
    assert_eq!(effective_listen_host(loopback, true), loopback);
    assert_eq!(effective_listen_host(unspecified, true), loopback);
}

// ---- 在线重绑 ----

/// 在回环的临时端口上起服务 → 触发重绑（换一个临时端口）
/// → 旧端口不再应答、新端口应答；丢弃退出标志后循环正常收尾。
#[tokio::test]
async fn serve_loop_rebinds_to_new_port() {
    let tmp = std::env::temp_dir().join(format!("cirrus-rebind-test-{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("config")).unwrap();
    let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
    let state = core::state::AppState::build(
        0,
        crate::core::config::AppSettings::default(),
        tmp.join("config"),
        tmp.join("cache"),
        rebind_tx.clone(),
    );
    let app = axum::Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
    // 不读代理环境变量：测试只打回环。
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let first = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let old_port = first.local_addr().unwrap().port();
    let (quit_tx, quit_rx) = tokio::sync::watch::channel(false);
    let loop_task = tokio::spawn(serve_loop(
        Arc::clone(&state),
        app,
        first,
        old_port,
        rebind_rx,
        quit_rx,
    ));

    // 旧端口应答。
    assert_eq!(
        http.get(format!("http://127.0.0.1:{old_port}/ping"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    // 预占一个新端口（绑了再放，拿到可用端口号）。
    let second = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let new_port = second.local_addr().unwrap().port();
    drop(second);

    // 触发重绑，应答实际端口。
    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    rebind_tx
        .send(RebindRequest {
            host: IpAddr::from(Ipv4Addr::LOCALHOST),
            port: new_port,
            reply: reply_tx,
        })
        .unwrap();
    assert_eq!(reply_rx.await.unwrap().unwrap(), new_port);

    // 新端口应答、旧端口不再应答。
    assert_eq!(
        http.get(format!("http://127.0.0.1:{new_port}/ping"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );
    assert!(
        tokio::net::TcpStream::connect((Ipv4Addr::LOCALHOST, old_port))
            .await
            .is_err(),
        "旧端口应拒绝连接"
    );

    // 结束：丢弃退出标志的发送端 → 优雅收尾未来解出 → serve_loop 返回。
    drop(quit_tx);
    loop_task.await.unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
}

/// 有效监听地址换算已经由设置层覆盖；这里锁定 serve_loop 对重绑失败
/// 的回退路径：换绑到不可能绑定的地址时，监听留在原端口并应答原因。
#[tokio::test]
async fn serve_loop_keeps_old_listener_on_failed_rebind() {
    let tmp = std::env::temp_dir().join(format!("cirrus-rebind-fail-{}", std::process::id()));
    std::fs::create_dir_all(tmp.join("config")).unwrap();
    let (rebind_tx, rebind_rx) = tokio::sync::mpsc::unbounded_channel();
    let state = core::state::AppState::build(
        0,
        crate::core::config::AppSettings::default(),
        tmp.join("config"),
        tmp.join("cache"),
        rebind_tx.clone(),
    );
    let app = axum::Router::new().route("/ping", axum::routing::get(|| async { "ok" }));
    let http = reqwest::Client::builder().no_proxy().build().unwrap();

    let first = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let old_port = first.local_addr().unwrap().port();
    let (quit_tx, quit_rx) = tokio::sync::watch::channel(false);
    let loop_task = tokio::spawn(serve_loop(
        Arc::clone(&state),
        app,
        first,
        old_port,
        rebind_rx,
        quit_rx,
    ));

    // 占住另一个端口，让换绑必然失败（同端口冲突）。
    let blocker = tokio::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .unwrap();
    let blocked_port = blocker.local_addr().unwrap().port();

    let (reply_tx, reply_rx) = tokio::sync::oneshot::channel();
    rebind_tx
        .send(RebindRequest {
            host: IpAddr::from(Ipv4Addr::LOCALHOST),
            port: blocked_port,
            reply: reply_tx,
        })
        .unwrap();
    let reason = reply_rx.await.unwrap().unwrap_err();
    assert!(reason.contains("失败"), "应答应说明原因：{reason}");

    // 旧端口仍在服务。
    assert_eq!(
        http.get(format!("http://127.0.0.1:{old_port}/ping"))
            .send()
            .await
            .unwrap()
            .status(),
        200
    );

    drop(quit_tx);
    loop_task.await.unwrap();
    let _ = std::fs::remove_dir_all(&tmp);
}
