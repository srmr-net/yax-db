# Managing QT3 and QT4 as Git submodules

YAX-DB can pin the [W3C QT3](https://github.com/w3c/qt3tests) and
[QT4CG QT4](https://github.com/qt4cg/qt4tests) test suites to specific
commits. Git stores the repository URLs in `.gitmodules` and records each
suite's commit in the parent repository. Upstream changes only affect
the [conformance baseline](qt-conformance.md) when we update those pins.

Run these commands from the YAX-DB repository root unless cloning a new
checkout. Ordinary `cargo test` runs do not require either suite.

## Register the suites once

Maintainers only need to do this once. If `git submodule status` already
lists both paths, skip to [populating a checkout](#populate-a-checkout).
If you already have standalone clones at these paths, check their remotes,
revisions and local changes first. Git can reuse an existing checkout.

```sh
git submodule add https://github.com/w3c/qt3tests.git tests/suites/qt3
git submodule add https://github.com/qt4cg/qt4tests.git tests/suites/qt4
```

HTTPS lets contributors fetch both public suites without GitHub SSH keys.
Git stages the two paths and generates these entries in `.gitmodules`.

```ini
[submodule "tests/suites/qt3"]
    path = tests/suites/qt3
    url = https://github.com/w3c/qt3tests.git
[submodule "tests/suites/qt4"]
    path = tests/suites/qt4
    url = https://github.com/qt4cg/qt4tests.git
```

Review the staged changes and commit only the submodule files and pins.
The push example assumes you are publishing from `master`.

```sh
git status
git submodule status
git diff --cached --submodule=log
git commit -m "Add QT3 and QT4 conformance test suites as submodules" \
    -- .gitmodules tests/suites/qt3 tests/suites/qt4
git push origin master
```

## Populate a checkout

To clone YAX-DB with both suites, run this from the parent directory.

```sh
git clone --recurse-submodules git@github.com:srmr-net/yax-db.git
```

A plain `git clone` leaves the suites unpopulated. In an existing checkout,
initialize both suites and check out the recorded revisions with

```sh
git submodule update --init --recursive
```

To fetch only QT3, use `git submodule update --init tests/suites/qt3`.
The catalogs live at `tests/suites/qt3/catalog.xml` and
`tests/suites/qt4/catalog.xml`.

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

Substitute `tests/suites/qt4` to update QT4. To update every registered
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
