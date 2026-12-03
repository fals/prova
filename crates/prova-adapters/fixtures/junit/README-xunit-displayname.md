# Real TRX of xUnit tests with a `DisplayName`

`xunit-displayname.trx` is the unedited TRX file written by

```sh
dotnet test --logger trx --filter FullyQualifiedName~Calc3.Tests.Adds
```

(.NET 9, Microsoft.NET.Test.Sdk 17.12.0, xunit 2.9.2,
xunit.runner.visualstudio 2.8.2) on a project whose
class `Calc3.Tests` has `[Fact] Adds_slow()` and
`[Fact(DisplayName = "adds two numbers")] AddsPretty()`. Its `testName` is
the display name, `TestMethod` gives the code's class and method (issue
#138).

`xunit-displayname-dotted.trx` is the same project's TRX for
`--filter FullyQualifiedName~Calc3.Tests.Muls`, which runs
`[Fact(DisplayName = "Calc3.Tests.Muls.v2")] MulsV2()`: a display name
that reads like a class `Muls` and its test `v2`.

`xunit-displayname-theory.trx` is its TRX for
`--filter FullyQualifiedName~Calc3.Tests.Sum`, which runs
`[Theory(DisplayName = "sums")] [InlineData(1)] [InlineData(2)] Sum(int x)`:
each case is named by the display name and its arguments (`sums(x: 1)`).

`xunit-displayname-collision.trx` is the TRX of
`--filter FullyQualifiedName~Calc3.Tests.Target` on a class with
`[Fact(DisplayName = "Calc3.Tests.TargetMore", Skip = "off")] Target()`
and `[Fact] TargetMore()`: two results under one name, the selected
method's skipped.

`xunit-displayname-console.txt` and `xunit-displayname-console.trx` are the
console output and TRX of one run of

```sh
dotnet test --logger trx --logger "console;verbosity=normal" \
  --filter "FullyQualifiedName~Calc3.Tests.Prod|FullyQualifiedName~Calc3.Tests.Sum"
```

with `[Theory(DisplayName = "sums")] [InlineData(1)] [InlineData(2)] Sum(int x)`
and `[Theory(DisplayName = "prod")] [InlineData(1, Skip = "off")] [InlineData(2)] Prod(int x)`:
the console shows the cases by their display names (`Skipped prod(x: 1)`).

`nunit-testcase.trx` is NUnit's (NUnit 4.2.2, NUnit3TestAdapter 4.6.0) for
`--filter FullyQualifiedName~Nu2.CalcTests` on
`[TestCase(1, Ignore = "off")] [TestCase(2)] Sq(int x)`,
`[TestCase(1, Ignore = "off")] SqSkip(int x)`, `[Test] SqSkipMore()` and
`[TestCase("a.b")] [TestCase("x(y)")] Str(string s)`: NUnit's `TestMethod`
name carries the case's arguments (`Sq(2)`).

`mstest-datarow-displayname.trx` is MSTest's (MSTest 3.6.4) for
`--filter FullyQualifiedName~Ms3.CalcTests.Add` on
`[DataTestMethod] [DataRow(1, 2)] [DataRow(3, 4, DisplayName = "three four")] Add(int a, int b)`:
the row without a display name is `Add (1,2)`, the other `three four`,
and neither's `TestMethod` has its arguments.

`xunit-displayname-colon.trx` is the unedited TRX file of

```sh
dotnet test X/X.csproj --logger "trx;LogFileName=/w/cap/add.trx" \
  --filter "FullyQualifiedName~Mix.T.Add"
```

(.NET SDK 9.0.321, same packages) on a class `Mix.T` with
`[Fact(Skip = "off")] Add()` and `[Fact(DisplayName = "Add::fast")]
AddFast()`: the selected method is skipped, and the test that ran has a
display name holding `::`, which reads like a place and its test
(release-candidate probe of 0.3.7).

`xunit-displayname-colon-only.trx` is the same project's TRX for
`--filter "FullyQualifiedName~Mix.T.AddFast"`: only the test shown as
`Add::fast` ran, and `Mix.T.Add` is in no case of the file.

`xunit-js-method.trx` is the unedited TRX of
`--filter "FullyQualifiedName~Mix.T.js"` on a class `Mix.T` with
`[Fact(Skip = "off")] js()` and `[Fact(DisplayName = "js more")] jsMore()`:
a method whose dotted name ends like a JavaScript file (`Mix.T.js`).

`xunit-test-file-shaped.trx` is the unedited TRX of
`--filter "FullyQualifiedName~Ns.test.ts"` on a class `Ns.test` with
`[Fact(Skip = "off")] ts()` and `[Fact(DisplayName = "ts more")] tsMore()`:
a .NET name shaped like a Vitest file (`Ns.test.ts`).

`xunit-js-class.trx` is the unedited TRX of
`--filter "FullyQualifiedName~Web.ts"` on classes `Web.ts`
(`[Fact(Skip = "off")] Run()`) and `Web.tsMore`
(`[Fact(DisplayName = "ts more pretty")] Pretty()`): a .NET class named
like a JavaScript file.
