# vitest-verbose-mixed.txt

The test lines and summary of `npx vitest run --reporter=verbose`
(Vitest 3.2.4, Node 26.12.0) on `src/calc.test.ts` (six passing tests in
`describe` blocks `Calc` and `CalcMore` and at the top level, one skipped)
and `src/off.test.ts` (one skipped test), unedited from `↓ src/off.test.ts`
to the `Duration` line. A project script printed them after
`dotnet test --logger trx` (release-candidate probe of 0.3.7).

# vitest-verbose-bare-file.txt

The test line and summary of
`npx vitest run --config vitest.all.config.ts --reporter=verbose calc.ts`
(same versions) with `include: ["src2/**/*.ts"]`: a test file named
without `.test.` or `.spec.` (`src2/calc.ts`, one passing test), unedited
from its `✓` line to the `Duration` line.
