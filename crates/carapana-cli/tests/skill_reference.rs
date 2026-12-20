#![cfg(unix)]

use std::process::Command;

#[test]
fn built_in_testing_reference_is_available_without_daemon_or_environment() {
    let run = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carapanan"))
            .env_clear()
            .args(arguments)
            .output()
            .unwrap()
    };

    let list = run(&["skills", "list"]);
    assert!(list.status.success());
    let list = String::from_utf8(list.stdout).unwrap();
    assert!(list.contains("testing"));
    assert!(list.contains("manual reference only"));

    let show = run(&["skills", "show", "testing"]);
    assert!(show.status.success());
    let show = String::from_utf8(show.stdout).unwrap();
    assert!(show.contains("Do not claim functionality without corresponding evidence"));
    assert!(show.contains("does not run checks or authorize tool execution"));

    let unknown = run(&["skills", "show", "nonexistent"]);
    assert!(!unknown.status.success());
    assert!(unknown.stdout.is_empty());
    assert!(String::from_utf8_lossy(&unknown.stderr).contains("unknown manual skill reference"));
}

#[test]
fn maintainability_reference_and_matcher_are_manual_and_independent() {
    let run = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carapanan"))
            .env_clear()
            .args(arguments)
            .output()
            .unwrap()
    };
    let list = run(&["skills", "list"]);
    assert!(list.status.success());
    assert!(String::from_utf8_lossy(&list.stdout).contains("maintainability"));
    let show = run(&["skills", "show", "maintainability"]);
    assert!(show.status.success());
    let guidance = String::from_utf8(show.stdout).unwrap();
    assert!(guidance.contains("local conventions"));
    assert!(guidance.contains("does not run checks or authorize tool execution"));
    for topic in ["maintainability", "duplication", "dead-code", "refactoring"] {
        let matched = run(&["skills", "match", "--topic", topic]);
        assert!(matched.status.success());
        assert!(String::from_utf8_lossy(&matched.stdout).contains("maintainability"));
    }
    let both = run(&[
        "skills",
        "match",
        "--topic",
        "unit",
        "--topic",
        "refactoring",
        "--topic",
        "duplication",
    ]);
    assert!(both.status.success());
    let both = String::from_utf8(both.stdout).unwrap();
    assert_eq!(both.matches("testing").count(), 1);
    assert_eq!(both.matches("maintainability").count(), 1);
}

#[test]
fn matcher_uses_explicit_topics_without_loading_or_running_skills() {
    let run = |arguments: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carapanan"))
            .env_clear()
            .args(arguments)
            .output()
            .unwrap()
    };
    let matched = run(&[
        "skills",
        "match",
        "--topic",
        "integration",
        "--topic",
        "smoke",
        "--topic",
        "integration",
    ]);
    assert!(matched.status.success());
    let matched = String::from_utf8(matched.stdout).unwrap();
    assert_eq!(matched.matches("testing").count(), 1);
    assert!(matched.contains("not loaded or enforced"));
    for topic in [
        "testing",
        "format",
        "lint",
        "build",
        "unit",
        "integration",
        "e2e",
        "smoke",
    ] {
        let result = run(&["skills", "match", "--topic", topic]);
        assert!(result.status.success());
        assert!(String::from_utf8_lossy(&result.stdout).contains("testing"));
    }

    let unknown = run(&["skills", "match", "--topic", "unrecognized-input"]);
    assert!(unknown.status.success());
    let unknown = String::from_utf8(unknown.stdout).unwrap();
    assert!(unknown.contains("No manual references matched"));
    assert!(!unknown.contains("unrecognized-input"));

    let too_long = "x".repeat(65);
    let invalid = run(&["skills", "match", "--topic", &too_long]);
    assert!(!invalid.status.success());
    assert!(invalid.stdout.is_empty());
    assert!(!String::from_utf8_lossy(&invalid.stderr).contains(&too_long));

    let mut arguments = vec!["skills", "match"];
    for _ in 0..33 {
        arguments.extend(["--topic", "testing"]);
    }
    let excessive = run(&arguments);
    assert!(!excessive.status.success());
    assert!(excessive.stdout.is_empty());
}
