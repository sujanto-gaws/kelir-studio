# The Kelir Studio action

It installs one released `kelir` and runs it in one of three modes.

| Mode | What it runs | Secrets |
|---|---|---|
| `validate` | `kelir fmt --check` and `kelir validate` | None. Any token the job holds is taken out of `kelir`'s environment |
| `plan` | `kelir plan`, saved as JSON; on a pull request the plan is kept in one comment | A token that can read |
| `apply` | `kelir apply`, and `kelir publish` with `publish: true` | A token that can write |

The token is `KELIR_TOKEN_<ENV>` (the environment's name in upper case, `-` as `_`) or `KELIR_TOKEN`, given to the step with `env:` from a secret. It is a Kelir service account's token (System Design §10.5 lists the grants).

## Inputs

| Input | | |
|---|---|---|
| `mode` | required | `validate`, `plan` or `apply` |
| `cli-version` | required | The release to install, such as `0.1.0`. There is no "latest" |
| `env` | plan, apply | An environment of `kelir.envs.json` |
| `working-directory` | `.` | The app's folder |
| `plan-artifact` | | `plan`: upload the plan under this name. `apply`: apply the plan in that artefact |
| `publish` | `false` | `apply` only |
| `comment` | `true` | `plan` only, and only on a pull request |
| `skip-grant-check` | `false` | `plan` only, for a token that only reads. See below |
| `github-token` | the job's | What the comment is posted with; it needs `pull-requests: write` |
| `comment-author` | `github-actions[bot]` | The login `github-token` posts as. Only that author's comment is taken for the plan's; set it with a token of your own |
| `cli-sha256` | | The SHA-256 the downloaded archive must have |
| `releases-url` | this repository's releases | For a mirror; it must be `https://` |

Outputs: `exit-code` (of `kelir`, as the CLI Specification §3 lists them), `has-changes` and `plan-path` (plan), and `summary`, one line.

## Two tokens

`kelir plan` blocks a plan its own token could not apply, which is right for a person and wrong for a pipeline that plans with one token and applies with another. Issue two tokens for one service account: one with the five read grants, for the jobs that plan, and one with all seventeen, kept as a secret of a protected GitHub environment, for the job that applies. Give the planning step `skip-grant-check: true`. The plan then says what its token lacks as a warning, and `kelir apply` checks the token that applies against the plan before it writes anything.

## What it refuses

- A mode it does not know, and a `plan` or `apply` with no environment or no token, before anything is downloaded.
- A download whose SHA-256 is not the one in the release's `SHA256SUMS`, or not `cli-sha256` when that is given. `SHA256SUMS` comes from the same place as the file, so it catches a damaged or swapped file and not a release that was replaced whole: give `cli-sha256` to hold the action to a file you have checked.
- An `apply` of a plan made from another commit, for another environment, or with uncommitted changes. `kelir` then refuses a plan that was edited, and one the environment has moved on from (exit 3).
- A Kelir the CLI does not support: `kelir` exits 7 and so does the step.
- A blocked plan: it is shown in the comment and the summary, the step fails with exit 4, and it is not uploaded.

## Examples

- [`examples/pull-request.yml`](examples/pull-request.yml): validate every pull request, plan those from this repository's branches.
- [`examples/staging.yml`](examples/staging.yml): apply and publish to staging on a push to `main`.
- [`examples/production.yml`](examples/production.yml): on a tag, plan, wait for a reviewer, then apply that plan.

## Testing it

`action/test/run.sh` runs the scripts as a runner does, against the stub Kelir and a stand-in for GitHub's comments.
