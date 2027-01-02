#![cfg(unix)]

use std::process::Command;

#[test]
fn explicit_budget_assessment_is_offline_and_does_not_infer_authorization() {
    let run = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_carapanan"))
            .env_clear()
            .args(args)
            .output()
            .unwrap()
    };
    for (count, expected) in [
        ("80", "remaining input tokens: 0"),
        ("81", "excess input tokens: 1"),
    ] {
        let result = run(&[
            "context-budget",
            "--window",
            "100",
            "--output-reserve",
            "20",
            "--upper-bound",
            count,
        ]);
        assert!(result.status.success());
        let text = String::from_utf8(result.stdout).unwrap();
        assert!(text.contains(expected));
        assert!(text.contains("does not authorize sending context"));
    }
    for extra in [&["--estimate", "1"][..], &[][..]] {
        let mut args = vec![
            "context-budget",
            "--window",
            "100",
            "--output-reserve",
            "20",
        ];
        args.extend_from_slice(extra);
        let result = run(&args);
        assert!(result.status.success());
        assert!(
            String::from_utf8(result.stdout)
                .unwrap()
                .contains("unverified")
        );
    }
    for args in [
        &["context-budget", "--window", "0", "--output-reserve", "1"][..],
        &[
            "context-budget",
            "--window",
            "100",
            "--output-reserve",
            "101",
        ][..],
        &[
            "context-budget",
            "--window",
            "100",
            "--output-reserve",
            "20",
            "--upper-bound",
            "1",
            "--estimate",
            "1",
        ][..],
    ] {
        let result = run(args);
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
}

#[test]
fn require_fit_fails_closed_for_unknown_estimated_and_excess_counts() {
    let run = |extra: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_carapanan"));
        command.env_clear().args([
            "context-budget",
            "--window",
            "100",
            "--output-reserve",
            "20",
            "--require-fit",
        ]);
        command.args(extra).output().unwrap()
    };
    let fits = run(&["--upper-bound", "80"]);
    assert!(fits.status.success());
    assert!(String::from_utf8_lossy(&fits.stdout).contains("does not authorize sending context"));
    for extra in [
        &["--upper-bound", "81"][..],
        &["--estimate", "1"][..],
        &[][..],
    ] {
        let result = run(extra);
        assert!(!result.status.success());
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("does not authorize sending context")
        );
    }
}
