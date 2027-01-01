# Release Runbook

How a version of SmallAIOS is released. The rules behind it are in the spec
`release-process`.

**The short form.** The version, the changelog and the notes are prepared on `develop`. A
rehearsal builds and checks everything without publishing. After the owner's go, `develop` is
merged into `main` with a merge commit and the tag is set on it. The tag gives a **draft**.
The owner reads the draft and publishes it; only then the container image appears and
`latest` moves. Last, `main` is merged back into `develop`.

**Who may do what.** Steps marked **[OWNER]** need the owner's go for this version, or are a
click that only the owner makes. Pushing a branch and opening a pull request need the owner's
go as well.

**A tag is never moved and never used twice.** If something is wrong after the tag, the
repair is the next patch version. See [Withdraw](#withdraw).

All commands run in the repository. Set the version once, without `v`:

```bash
V=0.3.0
```

## 0. Tools

```bash
cargo install just --locked
cargo install git-cliff --locked
cargo install cargo-release --locked
gh auth status          # the GitHub CLI, logged in
```

## 1. Before you start

- [ ] Everything planned for this version is merged into `develop`.
- [ ] The newest CI run on `develop` is green:
      `gh run list --workflow ci.yml --branch develop --limit 1`

## 2. Release branch

```bash
git fetch origin
git switch -c "release/$V" origin/develop
./scripts/suggest-release-bump.sh
```

The script reads the commits since the last version tag and prints `minor`, `patch` or `none`.
Before 1.0 a breaking change gives `minor`. If `$V` does not fit, stop and ask the owner. Run
it on this branch only: on `main` it sees no commits.

## 3. Version, changelog and notes

```bash
just release-dry-run "$V"     # shows what would change
just release "$V"             # asks once; with "y" it sets the version in every crate and commits
```

`just release` makes no tag and pushes nothing (`release.toml`).

It sets the version in this workspace only. `fuzz/oracles` is a workspace of its own whose
checked-in `Cargo.lock` names the version of `smallaios-security`, and the CI job "Crypto Checks"
builds it with `--locked`. Set it too and put it into the same commit:

```bash
cargo update --manifest-path fuzz/oracles/Cargo.toml -p smallaios-security
git add fuzz/oracles/Cargo.lock
git commit --amend --no-edit
```

Changelog. Normally:

```bash
just changelog "$V"
```

**For 0.3.0 only** name the newest commit that v0.2.1 already contained, because v0.2.1 was
squashed into `main` and the tool cannot find the border by itself. The changelog starts with
the commit after it:

```bash
just changelog 0.3.0 bf16d47
```

The heading of the new section carries the date of the day on which you run this, not the day
of the tag. If the tag (step 6) is planned for another day, write that day into the heading by
hand before the commit below.

Notes. `docs/releases/v$V.md` is written by hand and becomes the text of the release. It says
what works and where it was seen, what is only a library, what is not protected, what was
removed, what breaks, and which problems are known. A statement about speed or hardware names
its record. No line may still say "to be confirmed", the block "**Draft.**" must be gone, and
every relative link must lead to a file of the repository. The check also asks for one dated
section for `$V` in `CHANGELOG.md`. Links to files stay relative in
this file; the workflow turns them into full links at the tag for the release page. Check:

```bash
python3 scripts/release_files.py notes --version "$V"
```

Commit and open the pull request to `develop`:

```bash
git add CHANGELOG.md "docs/releases/v$V.md"
git commit -m "docs: changelog and notes for v$V"
git push -u origin "release/$V"
gh pr create --base develop --head "release/$V" \
  --title "chore: release v$V" \
  --body "Version, changelog and notes for v$V. Nothing is tagged or published by this."
```

Merge it when CI is green. **From now until the tag, nothing else is merged into `develop`.**
If something is merged, repeat step 4.

## 4. Rehearsal

The rehearsal runs the release workflow on `develop`. It builds every file, runs the tests on
Linux and macOS, builds the container image for both architectures, checks the notes and
writes `SHA256SUMS` and the text of the release page. It creates no draft and pushes nothing.

GitHub starts a workflow by hand only if the file on the default branch (`develop`) has the
start by hand. That is so from the first merge of this `release.yml` into `develop`. Before
that merge `gh workflow run` may answer with HTTP 422; this was not tried. The run also stops
in the job "Check and collect the release files" unless `Cargo.toml` on the branch has `$V`
and the notes are no draft, which is the state after step 3.

```bash
gh workflow run release.yml --ref develop -f version="$V" -f leave_out=nothing
sleep 10
gh run list --workflow release.yml --limit 1      # shows the id of the run
gh run watch <run id> --exit-status
```

If only the macOS job was cancelled, GitHub had no machine for it. Run it again:
`gh run rerun <run id> --failed`.

Fetch the files and check them:

```bash
gh run download <run id> --name "release-v$V" --dir "rehearsal-v$V"
(cd "rehearsal-v$V" && sha256sum --check --strict SHA256SUMS && ls)
```

The folder must hold exactly the files of `ci/release-files.toml` and `SHA256SUMS`. Keep the
folder: step 7 compares against it.

Read the text of the release page as it will be published, and open two of its links to files.
They lead to the tag `v$V`, so before the tag exists replace `v$V` by `develop` in the address:

```bash
gh run download <run id> --name "release-text-v$V" --dir "rehearsal-text-v$V"
less "rehearsal-text-v$V/notes.md"
```

Check the public interface against the last release. A step from 0.2 to 0.3 may break it;
read what the tool reports and name each break in the notes. `--release-type minor` is needed:
before 1.0 the tool takes a step like 0.2 to 0.3 for one that may break everything, and without
the option it makes no check at all and still ends well. With it, each break makes the command
end with an error, which is expected here. Read the line "Checked": it must not say "0 checks":

```bash
cargo install cargo-semver-checks --locked
cargo semver-checks check-release --release-type minor --baseline-rev v0.2.1 \
  -p smallaios-kernel -p smallaios-security -p smallaios-onnx-rt -p smallaios-net \
  -p smallaios-ipc -p smallaios-posix -p smallaios-container
```

The option `leave_out` exists to prove that the check stops a release. With `file`, `notes` or
`test-result` the run must end red in the job "Check and collect the release files". Use it
after every change to `release.yml`.

## 5. Board check **[OWNER, with the board]**

Only if `ci/release-files.toml` lists a board image. For v$V that is the archive
`smallaios-orin-nx-v$V.zip`: the kernel as `EFI/BOOT/BOOTAA64.EFI`, a `README.txt` and licences,
and nothing of NVIDIA and no model. `README.txt` names the SHA-256 of the kernel. To build and
check an archive with the same five files on a PC, without GitHub: `just orin-archive "$V"`,
which writes `build/orin-archive/smallaios-orin-nx-v$V.zip`. Its kernel has another SHA-256
than the one of the rehearsal and holds paths of the PC: do not publish it and do not use it
for this board check. Take the archive from the folder of the
rehearsal, unpack it and follow [docs/jetson-orin-uefi-boot.md](jetson-orin-uefi-boot.md): one boot
without GPU settings, one with the reference question. Stay with the board.

Write the SHA-256 of the booted kernel, the answer, speed and temperature into
`docs/benchmarks/granite-orin-bare-metal.md`. Keep this change on a branch of its own; it goes
to `develop` in step 9, after the tag.

## 6. Release pull request and tag **[OWNER]**

The owner reads `docs/releases/v$V.md` and gives the go for this version.

The date in the changelog must be the day of the tag; no script checks this. Compare:

```bash
grep -F "## [$V]" CHANGELOG.md
date +%F
```

If the tag will be set on another day, correct the date on `develop` through a pull request and
repeat step 4 first. Then:

```bash
gh pr create --base main --head develop \
  --title "feat!: release v$V" \
  --body "Release v$V. Merge with a merge commit, not squashed."
```

Use `feat:` or `fix:` without `!` if the version breaks nothing. When its checks are green,
merge it **with a merge commit**. A squash would hide every commit from `main`, and the
changelog and version tools would stop working:

```bash
gh pr merge <number> --merge
git fetch origin
git diff --stat origin/main origin/develop      # must print nothing
```

Set the tag on the merge commit and push it. Pushing the tag starts the release workflow. The
workflow creates a draft only for a tag whose commit is on `main`; this holds for a
pre-release such as `0.3.0-rc1` too:

```bash
git tag -a "v$V" -m "v$V" origin/main
git push origin "v$V"
```

## 7. Check the draft **[OWNER]**

The tag builds everything again and creates a draft. The draft is not public; the tag is.

```bash
gh run list --workflow release.yml --limit 1
gh run watch <run id> --exit-status
gh release view "v$V"
gh release download "v$V" --dir "draft-v$V"
(cd "draft-v$V" && sha256sum --check --strict SHA256SUMS)
```

If the run failed, no draft exists. If a job was only cancelled, run it again with
`gh run rerun <run id> --failed`. Anything else: see [Withdraw](#withdraw).

Board image: compare the kernel inside the draft's image with the one that was booted in
step 5.

```bash
for d in draft rehearsal; do
  unzip -q "$d-v$V/smallaios-orin-nx-v$V.zip" -d "$d-orin-v$V"
done
sha256sum "draft-orin-v$V/EFI/BOOT/BOOTAA64.EFI" "rehearsal-orin-v$V/EFI/BOOT/BOOTAA64.EFI"
```

Compare the kernels and not the zip files: those always differ, because `README.txt` names the
commit, and the merge commit on `main` is not the commit of the rehearsal. The kernels are equal
if the source and the build machine's folders are: the linker writes a hash where it would write
the time (`/Brepro` in `ci/release-files.toml`).

Same SHA-256: no boot is needed. Different: repeat the two boots of step 5 with the draft's
image, and write its SHA-256 into the record. The kernel in a published release must have a
board record.

## 8. Publish **[OWNER]**

```bash
gh release edit "v$V" --draft=false
```

Or press "Publish release" on the draft's page. Publishing starts the release workflow once
more. This time it builds the container image for both architectures again and pushes it:
`:$V`, the minor tag such as `:0.3`, and `latest`. It is a new build from the commit of the
tag, not the image of the rehearsal; the compiler is the one of `rust-toolchain.toml`, the base
image of the `Dockerfile` is not pinned. A pre-release gets only its own tag: a version with
`-`, such as `0.3.0-rc1`, or a release marked as pre-release on its page. `latest` and the
minor tag do not move if a newer full release is already published.

Check:

```bash
gh run list --workflow release.yml --limit 1
docker run --rm -d --name smallaios-check -p 8080:8080 "ghcr.io/smallaios/smallaios:$V"
curl -sf http://localhost:8080/healthz
docker exec smallaios-check /smallaios --health-check      # prints "ok", exit code 0
docker stop smallaios-check
docker buildx imagetools inspect "ghcr.io/smallaios/smallaios:$V"      # lists linux/amd64 and linux/arm64
```

`--health-check` asks the running server at `/healthz` and starts nothing itself, so it is run
inside the container that `docker run -d` started. Without a running server it ends with exit
code 1: `docker run --rm "ghcr.io/smallaios/smallaios:$V" --health-check` must fail.

Run the four `docker run`, `curl`, `docker exec`, `docker stop` lines on an x86-64 and on an
ARM64 machine.
Then download one file from the release page as a stranger would, and check it with the
command in the notes.

## 9. Merge `main` back into `develop`

`main` now has one commit that `develop` lacks: the merge commit. Without this step the next
release pull request cannot be merged. It must be a merge commit again.

```bash
git fetch origin
git switch -c "chore/merge-back-v$V" origin/develop
git merge --no-ff origin/main -m "chore: merge main back into develop after v$V"
```

If step 5 left a branch with the board record, merge it into this branch now. Then:

```bash
git push -u origin "chore/merge-back-v$V"
gh pr create --base develop --head "chore/merge-back-v$V" \
  --title "chore: merge main back into develop after v$V" \
  --body "Merge with a merge commit, not squashed."
gh pr merge <number> --merge
git fetch origin
git merge-base --is-ancestor origin/main origin/develop && echo "develop contains main"
```

## 10. After the release

- [ ] The release page shows the notes, every file of `ci/release-files.toml` and `SHA256SUMS`.
- [ ] The container answers on `/healthz` on both architectures (step 8).
- [ ] The documentation site shows the new version. It is deployed from `main`:
      `gh run list --workflow docs.yml --branch main --limit 1`. The `github-pages`
      environment must allow `main` for this.
- [ ] `develop` contains `main` (step 9).

## Withdraw

**Before the tag.** Nothing is public. Repair on `develop` through a normal pull request and
repeat step 4.

**After the tag, draft not published.** The tag stays where it is. Delete the draft, repair on
`develop`, and release the next patch version from step 1:

```bash
gh release delete "v$V" --yes       # without --cleanup-tag: the tag stays
```

**After publishing.** Do not delete the release or the tag: people may have them already. Put
a first line into the notes that says the version is withdrawn, why, and which version
replaces it:

```bash
gh release edit "v$V" --notes-file "docs/releases/v$V.md"
```

Point `latest` back to the version before (this needs a login to ghcr.io that may write
packages), then release the repair as the next patch version:

```bash
docker buildx imagetools create \
  --tag ghcr.io/smallaios/smallaios:latest ghcr.io/smallaios/smallaios:<version before>
```
