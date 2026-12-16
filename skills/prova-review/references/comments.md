# Review comments: payloads, anchors, posting

Contents: [Inline comment](#inline-comment) · [Payload](#payload) · [Check the anchors](#check-the-anchors) ·
[GitHub](#github) · [GitLab](#gitlab)

## Inline comment

Compact and on the changed line that causes the defect. A reader who sees
only this comment can tell what breaks, on which input, and how to see it
fail:

````markdown
**Two hosts get the same public port** (`onePortOneFlow`)

`10.0.0.5:40000` and `10.0.0.6:40000` both get `203.0.113.7:40000`: this line
keeps the source port without checking that an open flow holds it, so replies
for 10.0.0.6 can reach 10.0.0.5.

- Expected: the second flow gets a free port (40001 or 40002). Actual: 40000.
- Evidence: replayed, fails on `1a2b3c4`, prova run `5f1e2d3c`
- Fix: keep the source port only when it is free.

<details><summary>Test</summary>

```go
func TestReviewSamePortTwoHosts(t *testing.T) {
	g := nat.New("203.0.113.7")
	a := g.Open("10.0.0.5", 40000)
	b := g.Open("10.0.0.6", 40000)
	if a.Port == b.Port {
		t.Fatalf("10.0.0.5:40000 and 10.0.0.6:40000 both got 203.0.113.7:%d", a.Port)
	}
}
```

`go test -v -run '^TestReviewSamePortTwoHosts$' ./nat/`
</details>

<!-- prova-review:same-port-two-hosts -->
````

- One finding per comment; the title names the property.
- Concrete values, not `x` and `y`; expected and actual as the test prints them.
- The test is the one that failed in the cited run, unchanged, in a
  collapsed block. A `model-only` finding gives the Quint scenario instead,
  and says what a replay would need.
- No speculation, no list of other things that might break: those go in
  the report, not on the line.

## Payload

`review/comments.json`, one entry per finding:

```json
{
  "forge": "github",
  "pr": 42,
  "base_sha": "9f8e7d6...",
  "start_sha": "9f8e7d6...",
  "head_sha": "1a2b3c4...",
  "comments": [
    {
      "id": "same-port-two-hosts",
      "path": "nat/snat.go",
      "line": 57,
      "body": "**Two hosts get the same public port** ...\n\n<!-- prova-review:same-port-two-hosts -->"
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
git diff -U0 <base_sha>...<head_sha> -- nat/snat.go
```

Each hunk header `@@ -a,b +c,d @@` adds new-side lines `c` to `c+d-1`; a
missing `,d` means 1, and `d` of 0 adds none. A line outside every hunk
cannot be anchored: move the finding to the nearest changed line that causes
it, or put it in one summary comment (below), with its own marker.

## GitHub

Current head, then existing markers (a retry must not post twice):

```sh
gh pr view 42 --json headRefOid -q .headRefOid          # must equal head_sha
gh api --paginate repos/OWNER/REPO/pulls/42/comments -q '.[].body' \
  | grep -o 'prova-review:[a-z0-9-]*'
gh api --paginate repos/OWNER/REPO/issues/42/comments -q '.[].body' \
  | grep -o 'prova-review:[a-z0-9-]*'      # summary comments live here
```

Post one comment per finding not yet posted:

```sh
gh api repos/OWNER/REPO/pulls/42/comments \
  -f commit_id=<head_sha> -f path=nat/snat.go \
  -F line=57 -f side=RIGHT -F body=@body-same-port-two-hosts.md
```

Summary comment (findings without a changed line to anchor to):

```sh
gh api repos/OWNER/REPO/issues/42/comments -F body=@body-summary.md
```

## GitLab

```sh
glab mr view 42 -F json        # .diff_refs.head_sha must equal head_sha
glab api --paginate projects/:id/merge_requests/42/discussions \
  | grep -o 'prova-review:[a-z0-9-]*'      # includes notes without a position
```

Post one discussion per finding not yet posted:

```sh
glab api -X POST projects/:id/merge_requests/42/discussions \
  -F body=@body-same-port-two-hosts.md \
  -f 'position[position_type]=text' \
  -f 'position[base_sha]=<base_sha>' -f 'position[start_sha]=<start_sha>' \
  -f 'position[head_sha]=<head_sha>' \
  -f 'position[old_path]=nat/snat.go' \
  -f 'position[new_path]=nat/snat.go' \
  -F 'position[new_line]=57'
```

Summary comment: the same call with only `-F body=@body-summary.md` (no
`position[...]`), which starts a discussion on the MR itself.

If the head moved between the check and a post, stop: the remaining
comments would anchor to a version nobody reviewed.
