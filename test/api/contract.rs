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
