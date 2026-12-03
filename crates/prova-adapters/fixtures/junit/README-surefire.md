# Real Surefire report of a JUnit 5 class

`surefire-calc-more.xml` is
`target/surefire-reports/TEST-calc.CalcTestMore.xml` written by

```sh
mvn -B -o -q test -Dtest=calc.CalcTestMore -Dsurefire.failIfNoSpecifiedTests=false
```

(Apache Maven 3.9.16, maven-surefire-plugin 3.0.2, JUnit Jupiter 5.11.4,
Java 21) on a class `calc.CalcTestMore` with two passing tests `testAdd`
and `testMul`. Only its `<property>` lines (the machine's Java settings)
are left out. A project script ran it after `dotnet test --logger trx`,
so the run held a TRX file too (release-candidate probe of 0.3.7).

`surefire-nested.xml` is `TEST-calc.OnlyNestedTest$Inner.xml` from the same
setup, for

```sh
mvn -B -o -q test -Dtest=calc.OnlyNestedTest -Dsurefire.failIfNoSpecifiedTests=false
```

on a class `calc.OnlyNestedTest` whose own test `outer` is `@Disabled` and
whose `@Nested class Inner` has a passing `deep`: the nested class's
report holds both, under classes `calc.OnlyNestedTest` and
`calc.OnlyNestedTest$Inner` (its `<property>` lines left out too).
