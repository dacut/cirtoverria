# Agent rules

Key words MUST, MUST NOT, SHOULD, SHOULD NOT and MAY are as in RFC 2119 and RFC 8174. When you depart from a SHOULD, say
so and why in the PR. Cite rules by label.

Cirtoverria is a Rust-native, cloud/web-focused electronic CAD (EDA: electronic design automation) toolset with a focus
on KiCad compatibility (file formats, libraries, etc.). It is a derivative work of KiCad: some of its code is ported
from KiCad's source, and much of the rest is written to give the same results. `ATTRIBUTION.md` lists both.

## Security

- **SEC-01**: You MUST report a vulnerability only via the repository's private security advisory, never in public.
- **SEC-02**: You MUST keep secrets and personal details, except credits a person consented to, out of code, logs,
  fixtures and requests.
- **SEC-03**: Programs we ship MUST run with the privileges the user gave them and MUST NOT try to gain more. They MUST
  NOT hand work to a shell or scripting runtime (PowerShell, `cmd`, `osascript`, `sh`), or disguise a command line with
  base64 or similar. Prefer a library or OS call; if another executable is needed, launch it with an argument array, as
  `std::process::Command` does.

## Coding standards

Refer to `docs/architecture.md` for architecture decisions.

- **CODE-01**: The repository is a Cargo workspace. All Rust code MUST reside in crates in the `crates/` directory. Web
  code, such as the TypeScript UI, MUST reside in `web/`.
- **CODE-02**: All crates MUST start with `cva-` (Cirtoverria) as a namespacing mechanism for crates.io.
- **CODE-03**: Core libraries MUST be UI-agnostic—that is, they must not require a UI to operate.
- **CODE-04**: There SHOULD be at most one `use`, one `pub(crate) use`, and/or one `pub use` block at the top of a Rust
  file that groups everything, e.g.:

```rust
use {
    crate::foo,
    bar::baz,
    std::io::Write as _,
};

pub(crate) use {
    crate::internal::foo,
};

pub use {
    http::Request,
};
```

- **CODE-05**: You SHOULD create small crates that do a single task when possible.
- **CODE-06**: You MUST gate optional features using feature flags to reduce compiled code size.
- **CODE-07**: Changes SHOULD be committed to a branch and submitted as a pull request.
- **CODE-08**: A pull request SHOULD cover one issue and change nothing the fix does not need, except refactors; open
  an issue for other bugs found. Moving code and changing behavior SHOULD be separate PRs so a move reviews as a move.
- **CODE-09**: Fix what a lint reports; you SHOULD NOT silence it with an `allow` attribute or a lint-config edit.
- **CODE-10**: Non-test code SHOULD NOT panic.
- **CODE-11**: `unsafe` and `allow(unsafe_code)` MUST NOT be used.
- **CODE-12**: You SHOULD NOT present unsupported, partial or placeholder behavior as success: tell the user in GUI,
  CLI and automation results.
- **CODE-13**: Withdrawn.
- **CODE-14**: An append-only progress log SHOULD get a new fragment file per change, at the path `docs/progress/`, not
  an edit to the log, so parallel PRs don't conflict.
- **CODE-15**: A UI change SHOULD work by keyboard with no trap; keyboard navigation SHOULD move the focus, not only
  paint a highlight. Each control and drawn surface SHOULD expose its role, a translated name starting with its visible
  label, its state and whether it is editable. A change away from focus SHOULD be announced through a live region. Text
  SHOULD have 4.5:1 contrast and controls 3:1; color SHOULD NOT be the only signal. With each UI screenshot, also read
  the accessibility tree.
- **CODE-16**: Feature names MUST NOT use another company's trademarked product or feature names; describe it in our
  own words. The ban applies wherever a user can read the name; identifiers in code are exempt. Naming a format, a
  protocol or a program we interoperate with is fine as a plain statement of fact ("imports KiCad boards"). For each new
  feature name, you SHOULD search trademark registers and the vendor's published trademarks, and note the outcome in the
  PR. When in doubt, pick another name.
- **CODE-17**: For the Rust crates you changed, `cargo fmt`, `cargo clippy -p <crate> --all-targets`, and `cargo test`
  or `cargo nextest run -p <crate>` MUST pass.
- **CODE-18**: Every UI SHOULD reach WCAG 2.2 AA, with controls built to the matching WAI-ARIA Authoring Practices
  pattern. Users SHOULD always be able to see which element has focus, dismiss an overlay with Esc and land back on the
  element that opened it, and complete every drag operation some other way. OS preferences for contrast, text scale and
  reduced motion SHOULD be honored.
- **CODE-19**: When spawning another LLM session to work on code, that session MUST create a Git worktree under
  cirtoverria.worktrees/<branch-name> before reading or modifying any code. The cirtoverria.worktrees directory is at
  the same level as the cirtoverria worktree, which SHOULD always point to the `main` branch.

## Clean room and licenses

- **LIC-01**: You MUST NOT copy another product's code, assets or wording unless it has a license listed in `LIC-06` and
  has been recorded in `ATTRIBUTION.md`.
- **LIC-02**: You MUST NOT read other projects' source code unless it has a license listed in `LIC-06`. If you implement
  a technique described by the other project, either verbatim or in spirit, it MUST be recorded in `ATTRIBUTION.md` and,
  when practical, cited as a comment in the source code.
  - Examples of when it is impractical include, but are not limited to, languages such as JSON that do not allow
    comments and implementations that require you to make small adjustments in 3 or more disparate locations.
- **LIC-03**: An agent operating a proprietary app MUST only write a behavior specification; an agent writing code MUST
  NOT operate that app or read its install. While operating it, that agent MUST open only files that we or a contributor
  created, and MUST treat the app as a black box: no debugging, tracing or decompiling, and nothing taken from its
  installation.
- **LIC-04**: Every asset and fixture MUST be either our own work or, as an exception to LIC-01, obtained from its
  author's own release under a license in LIC-06. The change that adds it MUST also add its `ATTRIBUTION.md` row: path,
  author, source, version and license. Without a clear origin and license, it stays out. Test data under other licenses
  MUST NOT enter the repository; a test MAY download it using a manifest that fixes the URL, SHA-256 checksum and
  license.
- **LIC-05**: Font files SHOULD go in `fonts/`, not other repositories. `OFL-1.1` fonts MUST be taken from the upstream
  project's release. If a font declares a Reserved Font Name, any subset or edited version MUST use a different name.
  Reading fonts from the user's system at run time is fine, but you SHOULD NOT commit, embed or ship them.
- **LIC-06**: Dependencies MUST be available under the licenses below. For `A OR B`, either will do; for `A AND B`, both
  must be listed. To use any other license, get it added here in a separate PR before adding the dependency.
  - `0BSD`, `Apache-2.0`, `Apache-2.0 WITH LLVM-exception`, `BSD-2-Clause`, `BSD-3-Clause`, `BSL-1.0`, `CC0-1.0`,
    `CC-BY-4.0`, `CC-BY-SA-4.0`, `CDLA-Permissive-2.0`, `GPL-2.0-or-later`, `GPL-3.0-or-later`, `ISC`,
    `LGPL-2.0-or-later`, `LGPL-2.1-or-later`, `LGPL-3.0-or-later`, `MIT`, `MIT-0`, `MPL-2.0`, `NCSA`, `OFL-1.1`,
    `Unicode-3.0`, `Unlicense`, `Zlib`.
- **LIC-07**: You MUST NOT start KiCad.app's kicad-cli directly; use the background-only wrapper from `cva-kicad-cli`
- **LIC-08**: Work on formats and behavior SHOULD be based on published specifications, public documentation, the
  behavior specifications from LIC-03, and source code that LIC-02 allows, with the source named in the crate or module
  docs. What you recall about the insides of a proprietary product is not a source, and you MUST NOT use it.

## Tests

- **TEST-01**: A test SHOULD earn its place by guarding a behavior a plausible change could break and no other test
  catches. Tests SHOULD check behavior; they SHOULD NOT test code a reader can verify, wiring, constants or library
  behavior.
- **TEST-02**: Tests SHOULD assert relations ("inside", "wider than", "changed"). They SHOULD NOT assert exact values we
  chose or timings.
- **TEST-03**: A bug fix SHOULD add a test that fails without it, unless the fixed code is a few lines you can check by
  reading. A crash fix SHOULD also add its input to the crate's hostile-input sweep.
- **TEST-04**: Integration tests SHOULD be one binary per crate, `tests/it/main.rs`.
- **TEST-05**: You MUST NOT delete, weaken, `#[ignore]` or skip a test to make a check pass.
- **TEST-06**: Cuts and quarantines SHOULD be in a PR of their own, which MUST list every removed test and why. TEST-05
  has one exception: a test that has failed intermittently on at least two unrelated PRs MAY be marked
  `#[ignore = "flaky: #<issue>"]` while its issue is open. A test that fails consistently MUST NOT be.
- **TEST-07**: Malformed input SHOULD produce an error from every parser, decoder and command handler, never a panic or
  an endless loop. A change that adds a parser or decoder SHOULD also add its hostile-input sweep: a test that feeds it
  damaged data, such as files cut short, flipped bits and wrong lengths.
- **TEST-08**: A test SHOULD give the same result on every run and every supported OS. Join paths with `Path::join`,
  allow a tolerance when comparing calculated floats, and seed random input with a constant.
- **TEST-09**: If something a test needs is missing (a GPU, `kicad-cli`, a downloaded file), the test SHOULD report
  itself as skipped and name what was missing. It SHOULD NOT return early and count as passed.

## Pull requests

- **PR-01**: You SHOULD look through existing issues, PRs and the latest commits on `main` when you start, and once more
  when you are ready to open a PR. If an equal or better PR exists, you SHOULD NOT open yours.
- **PR-02**: You SHOULD NOT commit scratch files or your agent tool's own files (`.claude/`, `.cursor/`), or pass
  `--no-verify`.
- **PR-03**: If two fixes for the same failing check have failed, you SHOULD leave the PR a draft, say what fails and
  what you tried, and stop. A failure that also happens on `main` is not yours to fix; link the `main` run.
- **PR-04**: Until further notice, GitHub Copilot MUST NOT be used on a PR. This guidance will change as the tooling
  becomes available to us.
- **PR-05**: Before opening a PR, the review process in `## Reviews` MUST be done.
- **PR-06**: Keep the description brief. It SHOULD open with the benefit to the user, then link the issue (`Fixes #N`
  only if nothing remains to be done, otherwise `Part of #N` plus the remainder), explain the cause and the change, name
  the new tests, and list the checks you ran and the ones you skipped. You MUST NOT report a check that did not run as
  passed.
- **PR-07**: If a PR touches UI, it SHOULD describe which accessibility checks were done and how. You MUST NOT claim
  that a change works with screen readers unless it was tried with one.

## Reviews

- **REV-01**: Before a PR is opened, a separate agent MUST review the whole change locally, against `main`. It MUST
  report its findings to the original agent, not to GitHub. Each defect SHOULD cite the file and line and explain the
  problem. If there are no defects, the review SHOULD say what was checked.
- **REV-02**: The original agent MUST address each defect. The review SHOULD then be repeated until it finds no defects,
  up to 5 review cycles in total.
- **REV-03**: The details of each review cycle MUST be recorded in a git commit message: the defects found and how each
  was addressed, or what was checked if there were none. Put them in the commit that makes the fixes; if there is
  nothing to fix, use an empty commit (`git commit --allow-empty`).
