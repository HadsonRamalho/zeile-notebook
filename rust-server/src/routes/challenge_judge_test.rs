//! Challenges from creation to verdict, through the same routes the app uses.

use std::time::Duration;

use axum::http::StatusCode;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::routes::test_support::Owner;
use crate::test_toolchain;

const SUM_CPP: &str = "#include <iostream>\nint main() { long a, b; std::cin >> a >> b; std::cout << a + b << std::endl; }\n";
const SUM_GO: &str = "package main\n\nimport \"fmt\"\n\nfunc main() {\n\tvar a, b int\n\tfmt.Scan(&a, &b)\n\tfmt.Println(a + b)\n}\n";
const SUM_RUST: &str = "use std::io;\nfn main() {\n    let mut line = String::new();\n    io::stdin().read_line(&mut line).unwrap();\n    let sum: i64 = line.split_whitespace().map(|n| n.parse::<i64>().unwrap()).sum();\n    println!(\"{sum}\");\n}\n";
const SUM_ZIG: &str = r#"const std = @import("std");
pub fn main() !void {
    var input: [256]u8 = undefined;
    const size = try std.fs.File.stdin().read(&input);
    var numbers = std.mem.tokenizeAny(u8, input[0..size], " \n");
    var sum: i64 = 0;
    while (numbers.next()) |number| sum += try std.fmt.parseInt(i64, number, 10);
    var output: [32]u8 = undefined;
    _ = try std.fs.File.stdout().write(try std.fmt.bufPrint(&output, "{d}\n", .{sum}));
}
"#;
const PRODUCT_CPP: &str = "#include <iostream>\nint main() { long a, b; std::cin >> a >> b; std::cout << a * b << std::endl; }\n";

async fn post(owner: &Owner, path: &str, body: Value) -> Value {
    let (status, body) = owner.request("POST", path, body).await;
    assert!(status.is_success(), "{path}: {status} {body}");
    body
}

async fn challenge(owner: &Owner, extra: Value) -> String {
    let mut body = json!({
        "notebookId": owner.notebook_id,
        "slug": format!("sum-{}", Uuid::new_v4()),
        "title": "Sum",
        "statementMd": "Print the sum.",
        "languages": ["rust", "go", "cpp", "zig"],
        "timeLimitMs": 5000,
        "memLimitKb": 1048576,
    });
    for (key, value) in extra.as_object().expect("object") {
        body[key] = value.clone();
    }

    let created = post(owner, "/api/challenge/create", body).await;
    created["id"].as_str().expect("challenge id").to_string()
}

async fn add_case(owner: &Owner, id: &str, input: &str, expected: &str, hidden: bool) {
    post(
        owner,
        &format!("/api/challenge/{id}/test-cases"),
        json!({ "input": input, "expected": expected, "isHidden": hidden }),
    )
    .await;
}

async fn submit(owner: &Owner, id: &str, language: &str, code: &str) -> Value {
    let submission = post(
        owner,
        &format!("/api/challenge/{id}/submit"),
        json!({ "language": language, "code": code }),
    )
    .await;
    let path = format!(
        "/api/challenge/submissions/{}",
        submission["id"].as_str().expect("submission id")
    );

    for _ in 0..240 {
        let (status, body) = owner.request("GET", &path, Value::Null).await;
        assert_eq!(status, StatusCode::OK, "{body}");

        if !matches!(body["status"].as_str(), Some("queued" | "running")) {
            return body;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }

    panic!("the submission was never judged");
}

#[tokio::test]
async fn a_correct_solution_is_accepted_in_every_language() {
    for tools in [
        test_toolchain::RUST,
        test_toolchain::GO,
        test_toolchain::CPP,
        test_toolchain::ZIG,
    ] {
        if !test_toolchain::ready(tools) {
            return;
        }
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let id = challenge(&owner, json!({ "judgeMode": "io" })).await;
    add_case(&owner, &id, "2 3\n", "5\n", false).await;
    add_case(&owner, &id, "-4 1\n", "-3", true).await;

    for (language, code) in [
        ("rust", SUM_RUST),
        ("go", SUM_GO),
        ("cpp", SUM_CPP),
        ("zig", SUM_ZIG),
    ] {
        let judged = submit(&owner, &id, language, code).await;

        assert_eq!(judged["status"], "done", "{language}: {judged}");
        assert_eq!(judged["score"], 2, "{language}: {judged}");
        assert_eq!(judged["maxScore"], 2, "{language}: {judged}");
    }
}

#[tokio::test]
async fn a_wrong_or_invalid_solution_is_reported() {
    if !test_toolchain::ready(test_toolchain::CPP) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let id = challenge(&owner, json!({ "judgeMode": "io" })).await;
    add_case(&owner, &id, "2 2\n", "4\n", false).await;
    add_case(&owner, &id, "2 3\n", "5\n", false).await;

    let wrong = submit(&owner, &id, "cpp", PRODUCT_CPP).await;
    assert_eq!(wrong["status"], "done", "{wrong}");
    assert_eq!(wrong["score"], 1, "{wrong}");
    assert_eq!(wrong["results"][0]["verdict"], "AC", "{wrong}");
    assert_eq!(wrong["results"][1]["verdict"], "WA", "{wrong}");

    let invalid = submit(&owner, &id, "cpp", "int main() { not_declared(); }").await;
    assert_eq!(invalid["status"], "compile_error", "{invalid}");
}

#[tokio::test]
async fn running_the_samples_shows_output_and_verdict() {
    if !test_toolchain::ready(test_toolchain::CPP) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let id = challenge(&owner, json!({ "judgeMode": "io" })).await;
    add_case(&owner, &id, "2 3\n", "5\n", false).await;
    add_case(&owner, &id, "9 9\n", "18\n", true).await;

    let body = post(
        &owner,
        &format!("/api/challenge/{id}/run"),
        json!({ "language": "cpp", "code": SUM_CPP }),
    )
    .await;

    assert_eq!(body["compileError"], Value::Null, "{body}");
    assert_eq!(
        body["results"].as_array().map(Vec::len),
        Some(1),
        "hidden cases must not be listed: {body}"
    );
    assert_eq!(body["results"][0]["stdout"], "5\n", "{body}");
    assert_eq!(body["results"][0]["verdict"], "AC", "{body}");
}

#[tokio::test]
async fn generated_cases_are_judged_against_the_reference() {
    if !test_toolchain::ready(test_toolchain::CPP) {
        return;
    }
    let Some(owner) = Owner::create().await else {
        return;
    };

    let id = challenge(
        &owner,
        json!({
            "judgeMode": "property",
            "propertySpec": {
                "num_cases": 5,
                "seed": 7,
                "lines": [{ "count": 2, "min": 3, "max": 50 }],
            },
        }),
    )
    .await;
    post(
        &owner,
        &format!("/api/challenge/{id}/reference"),
        json!({ "solution": SUM_CPP, "language": "cpp" }),
    )
    .await;

    let right = submit(&owner, &id, "cpp", SUM_CPP).await;
    assert_eq!(right["status"], "done", "{right}");
    assert_eq!(right["score"], 5, "{right}");
    assert_eq!(right["maxScore"], 5, "{right}");

    // Every generated number is at least 3, so sum and product never match.
    let wrong = submit(&owner, &id, "cpp", PRODUCT_CPP).await;
    assert_eq!(wrong["status"], "done", "{wrong}");
    assert_eq!(wrong["score"], 0, "{wrong}");
}
