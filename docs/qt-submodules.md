# Managing QT3, QT4 and XSLT 3.0 as Git submodules

| Suite | Checkout | Purpose |
| --- | --- | --- |
| [W3C QT3](https://github.com/w3c/qt3tests) | `tests/suites/qt3` | XPath and XQuery 3.1 |
| [QT4CG QT4](https://github.com/qt4cg/qt4tests) | `tests/suites/qt4` | XPath, XQuery and XQuery Update |
| [W3C XSLT 3.0](https://github.com/w3c/xslt30-test) | `tests/suites/xslt30` | [Native XSLT conformance](xslt-design.md#delivery-and-acceptance) |

Git stores each URL in `.gitmodules`. The parent repository records the
exact suite commit in a separate entry at the checkout path. Both are
required to reproduce a checkout. Each suite has a top-level `catalog.xml`.
The [XSLT runner](xslt-conformance.md) tracks separate inventory and native execution baselines.

Run these commands from the YAX-DB repository root unless cloning a new
checkout. Ordinary `cargo test` runs do not require any of the suites.

## Register the suites once

Check `git submodule status` first. Run only the command for a missing
path. If all three are listed, skip to [populating a checkout](#populate-a-checkout).
If a standalone clone already exists at the path, check its remote,
revision and local changes before reusing it.

```sh
git submodule add https://github.com/w3c/qt3tests.git tests/suites/qt3
git submodule add https://github.com/qt4cg/qt4tests.git tests/suites/qt4
git submodule add https://github.com/w3c/xslt30-test.git tests/suites/xslt30
```

Git stages the URL mapping and the new pin. For XSLT, verify that the
index entry has mode `160000` and the same commit as the suite checkout.

```sh
git ls-files --stage tests/suites/xslt30
git -C tests/suites/xslt30 rev-parse HEAD
test -f tests/suites/xslt30/catalog.xml
git diff --cached --submodule=log
git commit -m "Add W3C XSLT 3.0 test suite" -- .gitmodules tests/suites/xslt30
```

## Populate a checkout

To clone YAX-DB with all three suites, run this from the parent directory.

```sh
git clone --recurse-submodules git@github.com:srmr-net/yax-db.git
```

A plain `git clone` leaves the suites unpopulated. In an existing checkout,
initialize all three suites and check out the recorded revisions with

```sh
git submodule update --init --recursive
```

To fetch only the XSLT suite, run the following commands. Substitute a
different checkout path from the table to fetch only QT3 or QT4.

```sh
git submodule update --init --recursive -- tests/suites/xslt30
git submodule status -- tests/suites/xslt30
```

## Follow changes to YAX-DB

After pulling changes or switching branches, update the suites to match
the pins in the current checkout.

```sh
git pull
git submodule update --init --recursive
```

For already populated suites, `git pull --recurse-submodules` is a convenient
alternative. A detached HEAD inside a submodule is normal. Git checks out
the exact commit selected by the parent repository.

## Upgrade a suite deliberately

**Use `update` to reproduce a pinned revision. Use `update --remote` to
try a newer upstream revision.** Review one suite at a time so changes in
test results are easier to trace.

```sh
git submodule update --remote tests/suites/qt3
git diff --submodule=log
```

Run the [conformance checks](qt-conformance.md#current-state) and review
changes in results before committing the new pin.

```sh
git commit -m "Update QT3 test suite revision" -- tests/suites/qt3
git push
```

Substitute `tests/suites/qt4` for QT4 or `tests/suites/xslt30` for XSLT.
For XSLT, review changes to `catalog.xml` and the test sets under `tests/`
within the suite. Track XSLT results separately from the QT profiles.

To update every registered
submodule together, run `git submodule update --remote` and review all
changed pins. Keep CI on the recorded revisions.

## Pin or restore a specific revision

Replace `<commit-hash>` with a reviewed upstream commit.

```sh
git -C tests/suites/qt3 fetch
git -C tests/suites/qt3 checkout <commit-hash>
git commit -m "Pin QT3 to selected conformance baseline" -- tests/suites/qt3
```

To abandon an **unstaged** revision change in a clean submodule, run
`git submodule update tests/suites/qt3`. This uses the parent index.
If you already staged the new pin, first run
`git restore --staged -- tests/suites/qt3` to restore the committed pin.

## Inspect and troubleshoot

| Command | Purpose |
| --- | --- |
| `git submodule status` | Show revisions. A leading `-` means uninitialized and `+` means the checkout differs from the index. |
| `git submodule init` | Register submodule configuration locally without fetching files. |
| `git submodule sync --recursive` | Refresh local URLs after a change to `.gitmodules`. |
| `git submodule foreach 'git status'` | Inspect local changes inside populated suites. |
| `git -C tests/suites/qt3 log -5 --oneline` | Inspect recent commits in QT3. |

Keep the submodule paths tracked. Store YAX-DB regression tests, generated
reports and baselines outside the suite directories so the upstream
checkouts stay clean.

See the [Git submodule manual](https://git-scm.com/docs/git-submodule)
for additional options.
