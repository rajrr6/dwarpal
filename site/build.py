#!/usr/bin/env python3
# Copyright 2026 The Dwarpal Authors
# SPDX-License-Identifier: Apache-2.0
"""Builds the docs site's sources from the README and the docs folder.

The README and docs/*.md stay the one source: each README section becomes a
page, and links between them are rewritten to the pages that now hold
their targets. Links to other files in the repository point at GitHub.
Fails if a link inside the site points at a heading that doesn't exist.
"""
import os
import re
import shutil
import sys

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(ROOT, "site", "build", "src")
BLOB = "https://github.com/rajrr6/dwarpal/blob/main/"
TREE = "https://github.com/rajrr6/dwarpal/tree/main/"

# (page file, title, source) where source is ("readme", "## heading"),
# ("file", repo path) or ("page", site/pages file). None makes a part title.
PAGES = [
    ("introduction.md", "Introduction", ("intro", None)),
    ("getting-started.md", "Getting started", ("page", "getting-started.md")),
    ("install.md", "Install", ("readme", "Install")),
    ("quickstart.md", "Quick start with Docker Compose", ("file", "docs/QUICKSTART.md")),
    ("building.md", "Building from source", ("readme", "Quick start")),
    None,
    ("configuration.md", "Configuration", ("readme", "Configuration")),
    ("dashboard.md", "Admin dashboard and API", ("readme", "Admin dashboard")),
    ("log-shipping.md", "Log shipping", ("readme", "Log shipping")),
    ("alerts.md", "Alerts", ("readme", "Alerts")),
    ("reliability.md", "Reliability targets", ("readme", "Reliability targets")),
    ("policies.md", "Policies", ("readme", "Policies")),
    ("attacks.md", "Attack detection", ("readme", "Attack detection")),
    ("portal.md", "Developer portal", ("readme", "Developer portal")),
    ("grpc.md", "gRPC", ("readme", "gRPC")),
    ("transforms.md", "Body and query transforms", ("readme", "Body and query transforms")),
    ("openapi.md", "OpenAPI", ("readme", "OpenAPI")),
    ("llm.md", "LLM token limits", ("readme", "LLM token limits")),
    ("plugins.md", "WebAssembly plugins", ("readme", "WebAssembly plugins")),
    ("secrets.md", "Secrets from Vault and KMS", ("file", "docs/SECRETS.md")),
    ("basic-auth.md", "HTTP Basic auth", ("readme", "HTTP Basic auth")),
    ("hmac-auth.md", "HMAC request signing", ("readme", "HMAC request signing")),
    ("maintenance.md", "Maintenance mode", ("readme", "Maintenance mode")),
    ("bot-blocking.md", "Bot blocking", ("readme", "Bot blocking")),
    ("consumer-groups.md", "Consumer groups", ("readme", "Consumer groups")),
    ("ext-auth.md", "External authorization", ("readme", "External authorization")),
    ("oauth-introspection.md", "OAuth token introspection", ("readme", "OAuth token introspection")),
    ("signed-requests.md", "Signed requests", ("readme", "Signed requests")),
    ("responses.md", "Gateway responses", ("readme", "Gateway responses")),
    None,
    ("kubernetes.md", "Kubernetes", ("file", "deploy/helm/dwarpal/README.md")),
    ("benchmarks.md", "Benchmarks", ("readme", "Benchmarks")),
    None,
    ("design.md", "Design", ("file", "docs/DESIGN.md")),
    ("security-review.md", "Security review", ("file", "docs/SECURITY-REVIEW.md")),
    ("threat-model.md", "Threat model", ("file", "docs/THREAT-MODEL.md")),
    ("roadmap.md", "Roadmap", ("file", "ROADMAP.md")),
    ("development.md", "Development", ("readme", "Development")),
]
PARTS = ["Guides", "Running it", "Internals"]


def slug(text):
    """GitHub's and mdBook's heading anchors."""
    text = re.sub(r"<[^>]+>", "", text).strip().lower()
    text = re.sub(r"[`*_\[\]()]", "", text)
    text = re.sub(r"[^\w\- ]", "", text)
    return text.replace(" ", "-")


def readme_sections(text):
    """The README split at its '## ' headings: (intro, {heading: body})."""
    parts = re.split(r"^## (.+)$", text, flags=re.M)
    sections = {}
    for i in range(1, len(parts), 2):
        sections[parts[i].strip()] = parts[i + 1]
    return parts[0], sections


def demote(body):
    """'### x' becomes '## x', and so on, outside code blocks."""
    out, fence = [], False
    for line in body.split("\n"):
        if line.lstrip().startswith("```"):
            fence = not fence
        if not fence and re.match(r"^#{3,6} ", line):
            line = line[1:]
        out.append(line)
    return "\n".join(out)


def headings(md):
    found, fence = set(), False
    for line in md.split("\n"):
        if line.lstrip().startswith("```"):
            fence = not fence
        m = None if fence else re.match(r"^#{1,6} (.+)$", line)
        if m:
            found.add(slug(m.group(1)))
    return found


def main():
    readme = open(os.path.join(ROOT, "README.md"), encoding="utf-8").read()
    intro, sections = readme_sections(readme)

    # Content of each page, and where every repo file and README anchor lives.
    content, file_page, anchor_page, src_of = {}, {}, {}, {}
    for entry in PAGES:
        if entry is None:
            continue
        page, title, (kind, arg) = entry
        if kind == "intro":
            body = re.sub(r"^# .*\n", "", intro, count=1)
            body += "\n## What works today\n" + sections["What works today"]
            md, src = f"# {title}\n" + body, "README.md"
        elif kind == "readme":
            if arg not in sections:
                sys.exit(f"README has no '## {arg}' section")
            md, src = f"# {title}\n" + demote(sections[arg]), "README.md"
            anchor_page[slug(arg)] = page
            for h in headings(md):
                anchor_page.setdefault(h, page)
        elif kind == "file":
            text = open(os.path.join(ROOT, arg), encoding="utf-8").read()
            text = re.sub(r"^# .*\n", "", text, count=1)
            md, src = f"# {title}\n" + text, arg
            file_page[arg] = page
        else:
            md = open(os.path.join(ROOT, "site", "pages", arg), encoding="utf-8").read()
            src = None
        content[page], src_of[page] = md, src
    # README sections that are short pointers to a page of their own.
    anchor_page.setdefault("roadmap", "roadmap.md")
    anchor_page.setdefault("design", "design.md")
    for h in headings(content["introduction.md"]):
        anchor_page.setdefault(h, "introduction.md")
    file_page["README.md"] = "introduction.md"

    errors = []

    def rewrite(page, md):
        src = src_of[page]
        base = os.path.dirname(src) if src else None

        def fix(m):
            text, target = m.group(1), m.group(2)
            if re.match(r"^[a-z]+:", target) or src is None:
                return m.group(0)
            path, _, frag = target.partition("#")
            repo = os.path.normpath(os.path.join(base, path)) if path else src
            if repo == "README.md" and frag:
                to = anchor_page.get(frag)
                if not to:
                    errors.append(f"{page}: no heading for #{frag}")
                    return m.group(0)
                return f"[{text}]({to}#{frag})"
            if repo in file_page:
                return f"[{text}]({file_page[repo]}" + (f"#{frag})" if frag else ")")
            if not os.path.exists(os.path.join(ROOT, repo)):
                errors.append(f"{page}: link to missing file {repo}")
            url = (TREE if os.path.isdir(os.path.join(ROOT, repo)) else BLOB) + repo
            return f"[{text}]({url}" + (f"#{frag})" if frag else ")")

        return re.sub(r"\[([^\]]*)\]\(([^)\s]+)\)", fix, md)

    shutil.rmtree(OUT, ignore_errors=True)
    os.makedirs(OUT)
    summary = ["# Summary", ""]
    part = iter(PARTS)
    for entry in PAGES:
        if entry is None:
            summary += ["", f"# {next(part)}", ""]
            continue
        page, title, _ = entry
        out = rewrite(page, content[page])
        open(os.path.join(OUT, page), "w", encoding="utf-8").write(out)
        summary.append(f"- [{title}]({page})")
    open(os.path.join(OUT, "SUMMARY.md"), "w", encoding="utf-8").write("\n".join(summary) + "\n")

    # Links between pages must land on a heading that exists.
    for page in content:
        md = open(os.path.join(OUT, page), encoding="utf-8").read()
        for to, frag in re.findall(r"\]\(([a-z0-9\-]+\.md)(?:#([^)]+))?\)", md):
            if to not in content:
                errors.append(f"{page}: link to missing page {to}")
            elif frag and slug(frag) not in headings(open(os.path.join(OUT, to), encoding="utf-8").read()):
                errors.append(f"{page}: {to} has no heading #{frag}")
    if errors:
        sys.exit("\n".join(errors))
    print(f"wrote {len(content)} pages to {os.path.relpath(OUT, ROOT)}")


if __name__ == "__main__":
    main()
