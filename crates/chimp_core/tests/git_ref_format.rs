//! `chimp_core::refname` mirrors `git check-ref-format --branch` rules.

use chimp_core::refname::is_valid_branch_name;

#[test]
fn accepts_ordinary_names() {
    for ok in [
        "main",
        "feature/1234-fix-login",
        "users/jw/x_y",
        "a.b",
        "release/1.2.3",
    ] {
        assert!(is_valid_branch_name(ok), "{ok}");
    }
}

#[test]
fn rejects_invalid_names() {
    for bad in [
        "",
        "-x",
        "a..b",
        "a b",
        "a~b",
        "a^b",
        "a:b",
        "a?b",
        "a*b",
        "a[b",
        "a\\b",
        "a/",
        "/a",
        "a//b",
        "a.",
        "a.lock",
        "a/.b",
        "a/b.lock/c",
        "@",
        "a@{b",
        "x\u{7f}",
        "tab\tname",
        "HEAD",
    ] {
        assert!(!is_valid_branch_name(bad), "{bad:?}");
    }
}
