"""@summary Check maintained Markdown documentation links, anchors and hygiene.

Checks every tracked Markdown file except the legacy `.agents/` skill projection:
relative inline/reference links resolve inside the repository, GitHub-style heading
anchors exist, and maintained prose contains no private evidence-directory paths
(`.analysis/`), task/issue/comment references or private worktree names. Root
`AGENTS.md` is allowed to mention `.analysis/` because it defines the ignored
evidence-directory rule.

Run from anywhere with: `python tools/repository/check_docs.py`
"""

import re
import subprocess
import sys
import unicodedata
import urllib.parse
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LEGACY_PREFIX = ".agents/"

# Maintained-prose hygiene rules. These reject private evidence/task pointers, not audit
# finding identifiers (for example ADR references to BND/HYG/FLG findings).
HYGIENE_RULES = (
    ("private evidence path", re.compile(r"(?<![A-Za-z0-9_])\.analysis(?:/|\b)")),
    ("private task reference", re.compile(r"\btask-\d+\b", re.I)),
    ("private task reference", re.compile(r"\btasks?\s+\d+\b", re.I)),
    ("private issue/comment reference", re.compile(r"\b(?:issue|comment|PR)\s*#?\d+\b", re.I)),
    ("private process reference", re.compile(r"\b(?:closure comment|status comments?|task evidence note)\b", re.I)),
    ("private worktree reference", re.compile(r"\bwt-[a-z0-9-]+\b")),
)
HASH_ISSUE_RULE = ("private issue reference", re.compile(r"(?<![A-Za-z0-9_])#\d{2,4}\b"))
AGENTS_ANALYSIS_EXEMPT = "AGENTS.md"

INLINE_LINK = re.compile(r"!?\[([^\]]*)\]\(([^)]+)\)")
REFERENCE_DEF = re.compile(r"^\s{0,3}\[[^\]]+\]:\s*(\S+)")
HEADING = re.compile(r"^#{1,6}\s+(.*?)\s*#*\s*$")
HTML_ID = re.compile(r'<a\s+(?:name|id)="([^"]+)"', re.I)
SCHEME = re.compile(r"^[a-zA-Z][a-zA-Z0-9+.-]*:")
FENCE = re.compile(r"^\s*(```+|~~~+)")
URL_OR_LINK_TARGET = re.compile(r"https?://[^\s)>]+|\]\([^)]*\)")


def strip_code(text):
    """@summary Blank fenced code and inline code while preserving line numbers."""
    out = []
    fence = None
    for line in text.splitlines():
        match = FENCE.match(line)
        if match:
            if fence is None:
                fence = match.group(1)[0] * len(match.group(1))
            elif match.group(1).startswith(fence):
                fence = None
            out.append("")
            continue
        if fence is not None:
            out.append("")
            continue
        out.append(re.sub(r"`[^`]*`", "", line))
    return "\n".join(out)


def slugify(heading):
    """@summary GitHub-style heading anchor for the subset used by this repository."""
    heading = re.sub(r"!\[[^\]]*\]\([^)]*\)", "", heading)
    heading = re.sub(r"\[([^\]]*)\]\([^)]*\)", r"\1", heading)
    heading = heading.replace("`", "").strip().lower()
    chars = []
    for ch in heading:
        if ch.isalnum() or ch in " -_":
            chars.append(ch)
        elif ch in "'\u2019":
            continue
        else:
            category = unicodedata.category(ch)
            if category.startswith("P") or category.startswith("S"):
                continue
            chars.append(ch)
    return "".join(chars).replace(" ", "-")


def heading_anchors(path):
    """@summary Return the GitHub-style anchor ids and explicit HTML ids of a Markdown file."""
    seen = {}
    anchors = set()
    fence = None
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        match = FENCE.match(line)
        if match:
            token = match.group(1)[0] * 3
            if fence is None:
                fence = token
            elif fence == token:
                fence = None
            continue
        if fence is not None:
            continue
        anchors.update(hid.lower() for hid in HTML_ID.findall(line))
        heading = HEADING.match(line)
        if heading:
            base = slugify(heading.group(1))
            if not base:
                continue
            count = seen.get(base, 0)
            anchors.add(base if count == 0 else f"{base}-{count}")
            seen[base] = count + 1
    return anchors


def parse_target(raw):
    """@summary Extract the destination from one Markdown link body."""
    raw = raw.strip()
    if raw.startswith("<"):
        raw = raw[1:raw.find(">")] if ">" in raw else raw[1:]
    else:
        title = re.match(r"^(\S+)\s+[\"\'(].*$", raw)
        if title:
            raw = title.group(1)
    return raw.strip("<>")


def tracked_markdown():
    """@summary Tracked maintained Markdown files, excluding the legacy `.agents/` projection."""
    result = subprocess.run(["git", "ls-files", "-z", "*.md"], cwd=ROOT, capture_output=True, check=True)
    paths = result.stdout.decode("utf-8").split("\0")
    return [ROOT / rel for rel in paths if rel and not rel.startswith(LEGACY_PREFIX) and (ROOT / rel).exists()]


def check_links(files):
    """@summary Verify relative links, repository containment and Markdown heading anchors."""
    errors = []
    anchors_cache = {}
    links_checked = 0
    anchors_checked = 0
    for path in files:
        rel = path.relative_to(ROOT).as_posix()
        text = path.read_text(encoding="utf-8", errors="replace")
        clean_lines = strip_code(text).splitlines()
        targets = []
        for number, line in enumerate(clean_lines, 1):
            for match in INLINE_LINK.finditer(line):
                targets.append((number, match.group(2)))
            reference = REFERENCE_DEF.match(line)
            if reference:
                targets.append((number, reference.group(1)))
        for number, raw in targets:
            target = parse_target(raw)
            if not target:
                continue
            if target.startswith("#"):
                fragment = target[1:]
                if fragment:
                    anchors_checked += 1
                    if path not in anchors_cache:
                        anchors_cache[path] = heading_anchors(path)
                    if fragment.lower() not in anchors_cache[path]:
                        errors.append(f"{rel}:{number}: missing anchor in {target}")
                continue
            if SCHEME.match(target):
                continue
            links_checked += 1
            path_part, _, fragment = target.partition("#")
            path_part = path_part.split("?", 1)[0]
            if path_part.startswith("/"):
                errors.append(f"{rel}:{number}: site-absolute link {target}")
                continue
            destination = (path.parent / urllib.parse.unquote(path_part)).resolve() if path_part else path
            if not destination.exists():
                errors.append(f"{rel}:{number}: missing link target {target}")
                continue
            try:
                destination.relative_to(ROOT)
            except ValueError:
                errors.append(f"{rel}:{number}: link escapes repository {target}")
                continue
            if fragment and destination.suffix.lower() == ".md":
                anchors_checked += 1
                if destination not in anchors_cache:
                    anchors_cache[destination] = heading_anchors(destination)
                if fragment.lower() not in anchors_cache[destination]:
                    errors.append(f"{rel}:{number}: missing anchor in {target}")
    return errors, links_checked, anchors_checked


def hygiene_errors(files):
    """@summary Reject private evidence-directory, task, issue, comment and worktree references."""
    errors = []
    for path in files:
        rel = path.relative_to(ROOT).as_posix()
        fence = None
        for number, line in enumerate(path.read_text(encoding="utf-8", errors="replace").splitlines(), 1):
            match = FENCE.match(line)
            if match:
                token = match.group(1)[0] * 3
                if fence is None:
                    fence = token
                elif fence == token:
                    fence = None
                continue
            for label, pattern in HYGIENE_RULES:
                if rel == AGENTS_ANALYSIS_EXEMPT and label == "private evidence path":
                    continue
                if pattern.search(line):
                    errors.append(f"{rel}:{number}: {label} ({pattern.search(line).group(0)!r})")
            if fence is None:
                prose = URL_OR_LINK_TARGET.sub("", line)
                label, pattern = HASH_ISSUE_RULE
                if pattern.search(prose):
                    errors.append(f"{rel}:{number}: {label} ({pattern.search(prose).group(0)!r})")
    return errors


def main():
    """@summary Run the documentation link/anchor/hygiene gate."""
    if hasattr(sys.stdout, "reconfigure"):
        sys.stdout.reconfigure(encoding="utf-8")
    files = tracked_markdown()
    link_errors, links_checked, anchors_checked = check_links(files)
    prose_errors = hygiene_errors(files)
    errors = link_errors + prose_errors
    if errors:
        print(f"Documentation check failed ({len(errors)} issue(s)):", file=sys.stderr)
        for error in errors:
            print(f"  {error}", file=sys.stderr)
        return 1
    print(f"Documentation check passed: {len(files)} Markdown files, {links_checked} relative links, "
          f"{anchors_checked} anchors checked; hygiene clean.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
