//! Medium tests for round 17 selection findings (ADR 0031 section 3), each
//! a real prova process over a scripted command: a smaller test cannot
//! cover the shell, the wrapper and the verdict together.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROVA: &str = env!("CARGO_BIN_EXE_prova");
const WORK_SH: &str = "b=0; while [ $b -lt 60000 ]; do b=$((b+1)); done; ";

fn workspace(name: &str) -> PathBuf {
    let d = std::env::temp_dir().join(format!("prova-r17sel-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap();
    d
}

fn prova(dir: &Path, args: &[&str]) -> Output {
    Command::new(PROVA)
        .args(args)
        .current_dir(dir)
        .env(
            "PROVA_HOME",
            PathBuf::from(format!("{}.home", dir.display())),
        )
        .output()
        .expect("run prova")
}

fn text(o: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
}

fn suite(d: &Path, name: &str, select: &str) {
    std::fs::write(
        d.join("prova.toml"),
        format!("[suite.{name}]\nrun = \"true\"\nselect = {select:?}\n"),
    )
    .unwrap();
}

/// Round 17 (python-make, java-maven): `{filter}` inside a wrapper's quoted
/// argument was split by the outer shell and expanded again by the inner.
#[test]
fn a_filter_in_a_wrapper_argument_reaches_the_inner_shell_as_one_word() {
    use std::os::unix::fs::PermissionsExt;
    let d = workspace("wrapper");
    let dev = d.join("dev");
    // Like `./dev`: the whole command is one argument, run by a new shell.
    std::fs::write(&dev, "#!/bin/sh\nexec sh -c \"$*\"\n").unwrap();
    std::fs::set_permissions(&dev, std::fs::Permissions::from_mode(0o755)).unwrap();
    suite(
        &d,
        "w",
        &format!("{WORK_SH}./dev \"printf 'test m::%s ... FAILED\\n' {{filter}}; exit 101\""),
    );
    let o = prova(&d, &["run", "w", "--select", "Calc$Div ision x"]);
    let out = text(&o);
    // One failing test with the whole text, not three, not expanded.
    assert!(out.contains("m::Calc$Div ision x"), "{out}");
}

/// Round 17 (pytest): a node id `tests/test_calc.py::test_ok` ran and
/// passed, and prova called the test missing.
#[test]
fn a_pytest_node_id_selection_counts_as_run() {
    let d = workspace("nodeid");
    suite(
        &d,
        "py",
        &format!(
            "{WORK_SH}echo 'collected 2 items / 1 deselected / 1 selected'; echo 'tests/test_calc.py::test_ok PASSED'; echo '1 passed, 1 deselected in 0.01s'; echo {{filter}} >/dev/null"
        ),
    );
    let o = prova(
        &d,
        &["run", "py", "--select", "tests/test_calc.py::test_ok"],
    );
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(!out.contains("did not run"), "{out}");
}

/// Round 17 (Go): `TestTable/x` with no such subtest ran only the parent.
#[test]
fn a_missing_go_subtest_is_not_a_pass_because_its_parent_ran() {
    let d = workspace("gosub");
    suite(
        &d,
        "go",
        &format!(
            "{WORK_SH}printf '=== RUN   TestTable\\n--- PASS: TestTable (0.00s)\\nPASS\\n'; echo {{filter}} >/dev/null"
        ),
    );
    let o = prova(&d, &["run", "go", "--select", "TestTable/x"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
}

/// Round 17: `adopt --verify` with a failing selected test said VERIFIED
/// and nothing of the failure.
#[test]
fn verify_says_the_selected_test_failed() {
    let d = workspace("verify-failed");
    suite(
        &d,
        "t",
        &format!(
            "{WORK_SH}printf 'test calc::%s ... FAILED\\n' {{filter}}; echo 'test result: FAILED. 0 passed; 1 failed; 0 ignored'; exit 101"
        ),
    );
    let o = prova(&d, &["adopt", "--verify", "t", "--filter", "divides"]);
    let out = text(&o);
    assert!(out.starts_with("SELECT OK"), "{out}");
    assert!(
        out.contains("failed") && out.contains("calc::divides"),
        "{out}"
    );
}

/// Round 17 (Java): one parameterized case cannot be selected in Surefire.
#[test]
fn verify_explains_that_surefire_selects_by_method() {
    let d = workspace("verify-param");
    suite(
        &d,
        "t",
        &format!(
            "{WORK_SH}echo 'test calc.CalcTest::addsMany(int, int, int)[1] ... ok'; echo 'test calc.CalcTest::addsMany(int, int, int)[2] ... ok'; echo {{filter}} >/dev/null"
        ),
    );
    let o = prova(
        &d,
        &[
            "adopt",
            "--verify",
            "t",
            "--filter",
            "calc.CalcTest::addsMany(int, int, int)[2]",
        ],
    );
    let out = text(&o);
    assert!(out.contains("selects by method"), "{out}");
    assert!(!out.contains("select is not selective"), "{out}");
}

/// Round 17: a selection that ran 0 tests blamed the level.
#[test]
fn verify_names_a_filter_that_reached_nothing() {
    let d = workspace("verify-zero");
    suite(
        &d,
        "t",
        &format!(
            "{WORK_SH}echo 'Tests run: 0, Failures: 0, Errors: 0, Skipped: 0'; echo {{filter}} >/dev/null"
        ),
    );
    let o = prova(
        &d,
        &["adopt", "--verify", "t", "--filter", "CalcTest$Division"],
    );
    let out = text(&o);
    assert!(out.contains("did not reach the framework"), "{out}");
    assert!(!out.contains("raise the level"), "{out}");
}

/// RC 0.3.6 probe: `tests/test_api.py` after the file became the package
/// `tests/test_api/`. `-k test_api.py` ran the package's own `test_api.py`,
/// and prova passed the selection. The lines are pytest 9.2's own output
/// for that run (`python -m pytest -v -rfE -k test_api.py`).
#[test]
fn a_pytest_file_selection_is_not_passed_by_a_package_of_its_name() {
    use std::os::unix::fs::PermissionsExt;
    let d = workspace("pyfilepkg");
    let fake = d.join("pytest");
    std::fs::write(
        &fake,
        format!(
            "#!/bin/sh\n{WORK_SH}cat <<'OUT'\n\
============================= test session starts ==============================\n\
platform linux -- Python 3.15.2, pytest-9.2.0, pluggy-1.7.0\n\
cachedir: .pytest_cache\n\
rootdir: {}\n\
collecting ... collected 3 items / 2 deselected / 1 selected\n\
\n\
tests/test_api/test_api.py::test_get PASSED                              [100%]\n\
\n\
======================= 1 passed, 2 deselected in 0.01s ========================\n\
OUT\n",
            d.display()
        ),
    )
    .unwrap();
    std::fs::set_permissions(&fake, std::fs::Permissions::from_mode(0o755)).unwrap();
    suite(&d, "py", "./pytest -v -rfE -k {filter}");
    let o = prova(&d, &["run", "py", "--select", "tests/test_api.py"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
}

/// Issue #138: an xUnit `DisplayName` ("adds two numbers") turned the
/// dotted check off, so `Calc3.Tests.Adds` passed when only `Adds_slow` and
/// the display-named `AddsPretty` ran. The TRX is xUnit's own
/// (prova-adapters fixtures/junit/xunit-displayname.trx).
#[test]
fn an_xunit_display_name_does_not_turn_the_selection_check_off() {
    let d = workspace("xunitdisplay");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname.trx"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{trx}' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.Adds"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
    // The display-named test itself is selected by its method.
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.AddsPretty"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}

/// Issue #138: an xUnit `DisplayName` that reads like a dotted name
/// (`Calc3.Tests.Muls.v2`) passed `Calc3.Tests.Muls` as a class of it,
/// though only the method `MulsV2` ran.
#[test]
fn an_xunit_display_name_is_not_read_as_a_class() {
    let d = workspace("xunitdotted");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname-dotted.trx"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{trx}' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.Muls"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.MulsV2"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}

/// Issue #138 review: an xUnit theory with a `DisplayName` names its cases
/// `sums(x: 1)`; one case is selected by its method and arguments.
#[test]
fn an_xunit_display_named_theory_case_is_selected_by_its_method() {
    let d = workspace("xunittheory");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname-theory.trx"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{trx}' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    for (sel, code) in [
        ("Calc3.Tests.Sum", 0),
        ("Calc3.Tests.Sum(x: 1)", 0),
        ("Calc3.Tests.Sum(x: 3)", 1),
    ] {
        let o = prova(&d, &["run", "d", "--select", sel]);
        let out = text(&o);
        // ADR 0041: a selection that ran no such test is a note; the exit
        // code (0) stays the verdict. `code` 1 marks the unselected ones.
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
        assert_eq!(
            out.contains("that test did not run"),
            code == 1,
            "{sel}: {out}"
        );
    }
}

/// Issue #138 probe: `Target` shown as `Calc3.Tests.TargetMore` (its
/// `DisplayName`) and skipped, next to the real `TargetMore` that passed.
/// The selected method did not run.
#[test]
fn a_display_name_taken_from_another_test_does_not_pass_its_selection() {
    let d = workspace("xunitcollision");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname-collision.trx"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{trx}' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.Target"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
    let o = prova(&d, &["run", "d", "--select", "Calc3.Tests.TargetMore"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}

/// Issue #138 probe: with the console logger beside TRX, the cases come
/// by their display names (`Skipped prod(x: 1)`). A skipped case, and a
/// case that does not exist, are not passes. Console and TRX are one real
/// run's (prova-adapters fixtures/junit/xunit-displayname-console.*).
#[test]
fn display_named_cases_beside_the_console_are_checked_by_their_method() {
    let d = workspace("xunitconsole");
    let f = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname-console"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}cat '{f}.txt'; mkdir -p TestResults && cp '{f}.trx' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    for (sel, code) in [
        ("Calc3.Tests.Prod(x: 1)", 1),
        ("Calc3.Tests.Sum(x: 3)", 1),
        ("Calc3.Tests.Sum(x: 1)", 0),
        ("Calc3.Tests.Prod", 0),
    ] {
        let o = prova(&d, &["run", "d", "--select", sel]);
        let out = text(&o);
        // ADR 0041: a selection that ran no such test is a note; the exit
        // code (0) stays the verdict. `code` 1 marks the unselected ones.
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
        assert_eq!(
            out.contains("that test did not run"),
            code == 1,
            "{sel}: {out}"
        );
    }
}

/// Issue #138 probe: NUnit's TRX names a case's method with its arguments
/// (`Sq(2)`); a case that ran passes its selection, an ignored one not.
#[test]
fn an_nunit_case_is_checked_by_its_method_and_arguments() {
    let d = workspace("nunitcase");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/nunit-testcase.trx"
    );
    suite(
        &d,
        "d",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{trx}' TestResults/r.trx && echo dotnet test --filter FullyQualifiedName~{{filter}} >/dev/null"
        ),
    );
    for (sel, code) in [
        ("Nu2.CalcTests.Sq(2)", 0),
        ("Nu2.CalcTests.Sq(1)", 1),
        ("Nu2.CalcTests.Sq", 0),
        ("Nu2.CalcTests.SqSkip", 1),
    ] {
        let o = prova(&d, &["run", "d", "--select", sel]);
        let out = text(&o);
        // ADR 0041: a selection that ran no such test is a note; the exit
        // code (0) stays the verdict. `code` 1 marks the unselected ones.
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
        assert_eq!(
            out.contains("that test did not run"),
            code == 1,
            "{sel}: {out}"
        );
    }
}

/// Issue #138 review: a suite that runs Go beside a .NET project (a TRX
/// file) selects a Go test by its package; the TRX file's tests are not
/// the only ones that ran. The Go lines are `go test -v`'s own.
#[test]
fn a_trx_file_does_not_hide_another_frameworks_tests() {
    let d = workspace("trxmixed");
    let trx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit/xunit-displayname.trx"
    );
    suite(
        &d,
        "m",
        &format!(
            "{WORK_SH}printf '=== RUN   TestAdd\\n--- PASS: TestAdd (0.00s)\\nPASS\\nok  \\texample.com/calc\\t0.012s\\n'; mkdir -p TestResults && cp '{trx}' TestResults/r.trx; echo make test T={{filter}} >/dev/null"
        ),
    );
    let o = prova(&d, &["run", "m", "--select", "example.com/calc::TestAdd"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}

/// A project script running `dotnet test --logger trx` beside another
/// framework, the way the 0.3.7 release-candidate probe found it: the
/// script hides the runner, and a dotted selection of the other framework
/// was checked against the TRX file's tests only, so it failed though its
/// tests ran and passed. The script copies real files: xUnit's TRX
/// (fixtures/junit/xunit-displayname.trx) and Surefire's report
/// (fixtures/junit/surefire-calc-more.xml).
fn script_beside_a_trx(d: &Path, more: &str) {
    script_beside(d, "xunit-displayname.trx", more);
}

fn script_beside(d: &Path, trx: &str, more: &str) {
    let fx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit"
    );
    suite(
        d,
        "w",
        &format!(
            "{WORK_SH}mkdir -p TestResults && cp '{fx}/{trx}' TestResults/r.trx; {more}echo ./all.sh {{filter}} >/dev/null"
        ),
    );
}

#[test]
fn a_java_class_beside_a_trx_file_is_checked_by_its_own_results() {
    let d = workspace("trxjava");
    let fx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit"
    );
    script_beside_a_trx(
        &d,
        &format!(
            "mkdir -p target/surefire-reports && cp '{fx}/surefire-calc-more.xml' target/surefire-reports/TEST-calc.CalcTestMore.xml; "
        ),
    );
    let o = prova(&d, &["run", "w", "--select", "calc.CalcTestMore"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    // Neither framework ran a test of this name: `Adds` is no method of
    // the TRX file's class (issue #138), whatever the script ran beside it.
    for sel in ["calc.CalcTestGone", "Calc3.Tests.Adds"] {
        let o = prova(&d, &["run", "w", "--select", sel]);
        let out = text(&o);
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
        assert!(out.contains("that test did not run"), "{sel}: {out}");
    }
}

/// pytest 9.2's own `-v` lines (`-k TestKX`, then `-k TestK`, which also
/// matches `TestKX`), printed by the script after the TRX is written.
fn pytest_beside_a_trx(d: &Path, lines: &str) {
    script_beside_a_trx(
        d,
        &format!(
            "printf '============================= test session starts ==============================\\nplatform linux -- Python 3.15.2, pytest-9.2.0, pluggy-1.7.0\\nrootdir: {}\\ncollecting ... collected 3 items\\n\\n{lines}\\n'; ",
            d.display()
        ),
    );
}

#[test]
fn a_pytest_class_beside_a_trx_file_is_checked_by_its_own_results() {
    let d = workspace("trxpytest");
    pytest_beside_a_trx(
        &d,
        "tests/test_mix.py::TestKX::test_a PASSED                                 [100%%]\\n\\n======================= 1 passed, 2 deselected in 0.16s ========================",
    );
    for sel in [
        "tests.test_mix.TestKX",
        "tests.test_mix",
        "test_mix.py",
        "tests/test_mix.py::TestKX",
    ] {
        let o = prova(&d, &["run", "w", "--select", sel]);
        let out = text(&o);
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
    }
}

#[test]
fn a_skipped_pytest_class_beside_a_trx_file_still_did_not_run() {
    let d = workspace("trxpyskip");
    pytest_beside_a_trx(
        &d,
        "tests/test_mix.py::TestK::test_a SKIPPED (off)                           [ 50%%]\\ntests/test_mix.py::TestKX::test_a PASSED                                 [100%%]\\n\\n================== 1 passed, 1 skipped, 1 deselected in 0.12s ==================",
    );
    let o = prova(&d, &["run", "w", "--select", "tests.test_mix.TestK"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
}

/// xUnit's `DisplayName = "Add::fast"` reads like a place and its test
/// (`Mix.T.Add` and `fast`): beside a script it passed `Mix.T.Add`, whose
/// test was skipped (fixtures/junit/xunit-displayname-colon.trx, 0.3.7
/// release-candidate probe), alone and beside a line in pytest's `-v`
/// format.
#[test]
fn a_display_name_holding_colons_does_not_pass_a_skipped_test() {
    let d = workspace("trxcolon");
    for more in [
        "",
        "printf 'tests/test_mix.py::TestKX::test_a PASSED                                 [100%%]\\n'; ",
    ] {
        script_beside(&d, "xunit-displayname-colon.trx", more);
        let o = prova(&d, &["run", "w", "--select", "Mix.T.Add"]);
        let out = text(&o);
        assert_eq!(o.status.code(), Some(0), "{more}: {out}");
        assert!(out.contains("that test did not run"), "{more}: {out}");
    }
}

/// The same display name when the selected method did not run at all: no
/// TRX case names `Mix.T.Add`, so the results of another framework are
/// looked at, and `Mix.T.Add::fast`, a .NET name with no place or class,
/// is none of them (fixtures/junit/xunit-displayname-colon-only.trx).
#[test]
fn a_display_name_holding_colons_is_no_other_frameworks_test() {
    let d = workspace("trxcolononly");
    script_beside(&d, "xunit-displayname-colon-only.trx", "");
    let o = prova(&d, &["run", "w", "--select", "Mix.T.Add"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
}

/// A Vitest file reads dotted (`calc.test.ts`) but is only Vitest's own
/// filter: a script that runs it beside `dotnet test` passes when it
/// passes (Vitest 3.2.4's own lines, tests/fixtures/vitest-verbose-mixed.txt).
#[test]
fn a_vitest_file_beside_a_trx_file_is_its_own_filter() {
    let d = workspace("trxvitest");
    let lines = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/vitest-verbose-mixed.txt"
    );
    script_beside_a_trx(&d, &format!("cat '{lines}'; "));
    let o = prova(&d, &["run", "w", "--select", "calc.test.ts"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}

/// A JUnit 5 class whose only tests that ran are in a `@Nested` class
/// (`calc.OnlyNestedTest$Inner`) ran, as in a Maven suite alone; its own
/// `@Disabled` test did not (fixtures/junit/surefire-nested.xml).
#[test]
fn a_java_class_run_by_its_nested_class_beside_a_trx_file_ran() {
    let d = workspace("trxnested");
    let fx = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../prova-adapters/fixtures/junit"
    );
    script_beside_a_trx(
        &d,
        &format!(
            "mkdir -p target/surefire-reports && cp '{fx}/surefire-nested.xml' 'target/surefire-reports/TEST-calc.OnlyNestedTest$Inner.xml'; "
        ),
    );
    let o = prova(&d, &["run", "w", "--select", "calc.OnlyNestedTest"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    let o = prova(&d, &["run", "w", "--select", "calc.OnlyNestedTest.outer"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
    assert!(out.contains("that test did not run"), "{out}");
}

/// A .NET method named like a JavaScript extension (`Mix.T.js`) is no
/// Vitest or Jest file: behind a script it is checked against the TRX
/// file, where it was skipped (fixtures/junit/xunit-js-method.trx, 0.3.7
/// release-candidate probe).
#[test]
fn a_dotnet_method_named_js_is_no_javascript_file() {
    for (trx, sel) in [
        ("xunit-js-method.trx", "Mix.T.js"),
        // Shaped like a Vitest file, too (xunit-test-file-shaped.trx).
        ("xunit-test-file-shaped.trx", "Ns.test.ts"),
        // A class, whose only test was skipped (xunit-js-class.trx).
        ("xunit-js-class.trx", "Web.ts"),
    ] {
        let d = workspace("trxjsmethod");
        script_beside(&d, trx, "");
        let o = prova(&d, &["run", "w", "--select", sel]);
        let out = text(&o);
        assert_eq!(o.status.code(), Some(0), "{sel}: {out}");
        assert!(out.contains("that test did not run"), "{sel}: {out}");
    }
}

/// A Vitest file named without `.test.` (`calc.ts`, run through an
/// `include` glob) is Vitest's own filter beside a TRX file that has no
/// such name (tests/fixtures/vitest-verbose-bare-file.txt).
#[test]
fn a_vitest_file_without_test_in_its_name_beside_a_trx_file_is_its_own_filter() {
    let d = workspace("trxvitestbare");
    let lines = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/tests/fixtures/vitest-verbose-bare-file.txt"
    );
    script_beside_a_trx(&d, &format!("cat '{lines}'; "));
    let o = prova(&d, &["run", "w", "--select", "calc.ts"]);
    let out = text(&o);
    assert_eq!(o.status.code(), Some(0), "{out}");
}
