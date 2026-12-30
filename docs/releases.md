# Releasing OSRS-MCP

Use a [Conventional Commit](https://www.conventionalcommits.org/en/v1.0.0/)
for the PR title and keep that prefix in the squash commit on `main`.
Release Please reads the merged commit. A PR number at the end is fine.

| Squash title | Effect from 0.1.0 |
| --- | --- |
| `fix: handle an empty queue` | 0.1.1 |
| `feat: report build identity` | 0.2.0 |
| `feat!: change the search response` | 0.2.0 before 1.0, major bump after 1.0 |
| `docs: clarify setup` or `chore: tidy fixtures` | No release on its own |

The largest change since the previous release wins. Use `!` or a
`BREAKING CHANGE:` footer for an incompatible change.

## Review and publish

1. Each push to `main` runs [Release Please](../.github/workflows/release-please.yml).
   It opens or refreshes one release PR when there are releasable changes.
   The first run starts from the existing 0.1.0 package at `7ede256`.
   Earlier history is excluded. Keep the bootstrap SHA fixed.
2. Review the proposed version in `Cargo.toml`, the local package entry in
   `Cargo.lock`, `.release-please-manifest.json` and the generated
   `CHANGELOG.md`. Check that all versions agree. If GitHub displays
   **Approve workflows to run**, inspect the diff and approve the CI run
   for that revision. [GitHub requires approval for workflows triggered by
   its own token](https://docs.github.com/en/actions/how-tos/write-workflows/choose-when-workflows-run/trigger-a-workflow).
3. After checks and human review, squash-merge the release PR. Keep the
   generated PR title, body, branch and pending label intact so the next run
   can recognise the merge. It creates the `vX.Y.Z` tag and GitHub Release.
   No binaries are uploaded and nothing is published to crates.io.

To retry a failed run, choose **Actions → Release Please → Run workflow** on
`main`. Check existing tags and releases before retrying a partial publication.

## Permissions

The [pinned action](https://github.com/googleapis/release-please-action)
uses the built-in GitHub token. Only the release job requests write access
to contents (branch, tag and release), pull requests and issues (labels).
The repository must allow GitHub Actions to create and approve pull requests.
This workflow never approves or merges a PR. Ordinary CI retains read-only
permissions. No additional secret is needed.
