---
name: stack-pull-requests
description: >
  Use before creating, updating, rebasing or merging a pull request whose branch is based on another unmerged branch, or
  that another open branch is based on. Covers GitHub stacked pull requests and how to catch up a conflicting pull
  request.
---

# Stack pull requests

GitHub links dependent pull requests into a stack and merges them together. The feature is newer than most training
data, so follow the linked pages instead of memory.

Stack only for a real dependency. Independent work gets its own branch from `develop`.

- **Create.** The bottom pull request targets `develop`. Each one above targets the head branch of the one below. Link
  them with `gh stack submit`, `gh stack link <bottom> ... <top>`, or
  `POST /repos/{owner}/{repo}/stacks` with `pull_requests` listed bottom to top.
- **Check.** The `stack` field of a pull request in the REST API says whether it is in a stack.
- **Merge.** Use `gh stack merge <pr> --squash --yes`, or `PUT /repos/{owner}/{repo}/pulls/{n}/merge-async` with
  `merge_method=squash` and then poll `GET .../merge-async/{uuid}`. This lands that pull request and every open one
  below it, all or nothing, as one commit each. GitHub rebases the ones above.
- **Never merge one layer on its own** with `gh pr merge` or `PUT .../pulls/{n}/merge`, linked or not. A squash
  replaces the lower commits, so every branch above conflicts in each shared file.
- **Catch up.** A stack needs linear history. After `develop` or a lower branch moves, run `gh stack rebase` and
  `gh stack push`, which pushes with `--force-with-lease`. Do not merge `develop` into a stacked branch.

A pull request outside a stack takes the ordinary squash merge. When it conflicts with `develop`, merge `develop` into
its branch. Do not open a replacement pull request.

Read more:

- [Concepts, rules and merge requirements](https://docs.github.com/en/pull-requests/reference/stacked-pull-requests)
- [`gh stack` commands](https://docs.github.com/en/pull-requests/reference/stacked-prs-cli-commands)
- [REST endpoints for stacks](https://docs.github.com/en/rest/pulls/stacks) and the
  [asynchronous merge](https://docs.github.com/en/rest/pulls/pulls#merge-a-pull-request-asynchronously)
- [Troubleshooting](https://docs.github.com/en/pull-requests/how-tos/merge-and-close-pull-requests/troubleshooting-stacked-pull-requests)
