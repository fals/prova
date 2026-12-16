# Review comments: payloads, anchors, posting

Contents: [Payload](#payload) · [Check the anchors](#check-the-anchors) ·
[GitHub](#github) · [GitLab](#gitlab)

## Payload

`review/comments.json`, one entry per finding:

```json
{
  "forge": "github",
  "pr": 1705,
  "base_sha": "9f8e7d6...",
  "start_sha": "9f8e7d6...",
  "head_sha": "1a2b3c4...",
  "comments": [
    {
      "id": "shared-peer-ip",
      "path": "pkg/migrate/restore.go",
      "line": 88,
      "body": "**ownReplacement violated** ...\n\n<!-- prova-review:shared-peer-ip -->"
    }
  ]
}
```

- `id` is stable for the finding (a slug, not a counter), so a retry finds
  the comment it already posted. The body ends with the marker
  `<!-- prova-review:<id> -->`.
- `line` is on the new side of the diff (the head file).
- `start_sha` is GitLab's; on GitHub it equals `base_sha`.
- The preview is the same entries as Markdown: path, line, the changed line
  quoted, and the body. Show it to the human; this is the dry run.

## Check the anchors

Before the preview, and again just before posting, every `line` must be a
line the diff adds, at `head_sha`:

```sh
git diff -U0 <base_sha>...<head_sha> -- pkg/migrate/restore.go
```

Each hunk header `@@ -a,b +c,d @@` adds new-side lines `c` to `c+d-1`; a
missing `,d` means 1, and `d` of 0 adds none. A line outside every hunk
cannot be anchored: move the finding to the nearest changed line that causes
it, or put it in one summary comment (below), with its own marker.

## GitHub

Current head, then existing markers (a retry must not post twice):

```sh
gh pr view 1705 --json headRefOid -q .headRefOid          # must equal head_sha
gh api --paginate repos/OWNER/REPO/pulls/1705/comments -q '.[].body' \
  | grep -o 'prova-review:[a-z0-9-]*'
gh api --paginate repos/OWNER/REPO/issues/1705/comments -q '.[].body' \
  | grep -o 'prova-review:[a-z0-9-]*'      # summary comments live here
```

Post one comment per finding not yet posted:

```sh
gh api repos/OWNER/REPO/pulls/1705/comments \
  -f commit_id=<head_sha> -f path=pkg/migrate/restore.go \
  -F line=88 -f side=RIGHT -F body=@body-shared-peer-ip.md
```

Summary comment (findings without a changed line to anchor to):

```sh
gh api repos/OWNER/REPO/issues/1705/comments -F body=@body-summary.md
```

## GitLab

```sh
glab mr view 1705 -F json        # .diff_refs.head_sha must equal head_sha
glab api --paginate projects/:id/merge_requests/1705/discussions \
  | grep -o 'prova-review:[a-z0-9-]*'      # includes notes without a position
```

Post one discussion per finding not yet posted:

```sh
glab api -X POST projects/:id/merge_requests/1705/discussions \
  -F body=@body-shared-peer-ip.md \
  -f 'position[position_type]=text' \
  -f 'position[base_sha]=<base_sha>' -f 'position[start_sha]=<start_sha>' \
  -f 'position[head_sha]=<head_sha>' \
  -f 'position[old_path]=pkg/migrate/restore.go' \
  -f 'position[new_path]=pkg/migrate/restore.go' \
  -F 'position[new_line]=88'
```

Summary comment: the same call with only `-F body=@body-summary.md` (no
`position[...]`), which starts a discussion on the MR itself.

If the head moved between the check and a post, stop: the remaining
comments would anchor to a version nobody reviewed.
