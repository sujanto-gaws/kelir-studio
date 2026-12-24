//! A plan as GitHub-flavoured Markdown, for one pull-request comment
//! (FR-PLAN-008, FR-CI-003).
//!
//! **Nothing from a file or the tenant is written as Markdown.** A key, a
//! title or a refusal's text may hold anything, and a comment that rendered it
//! could mention people, show a picture from elsewhere or close the block it
//! is in. Each such text goes in a code span, or has every character Markdown
//! or HTML reads escaped.
//!
//! The text is bounded, since a comment longer than GitHub takes is refused
//! whole: what does not fit is counted, and the reader is sent to the plan
//! file.

use std::fmt::Write;

use super::{Action, Plan, Verb};
use crate::model::{DefRef, Kind};

/// GitHub refuses a comment over 65 536 characters. This leaves room for what
/// a workflow adds around the plan.
pub const LIMIT: usize = 60_000;

/// What the plan is of, for the heading.
pub struct Subject<'a> {
    pub plugin_id: &'a str,
    pub version: &'a str,
    pub env: &'a str,
    pub kelir: &'a str,
    pub tenant: Option<&'a str>,
}

/// The first line of every plan comment for this environment, by which a
/// workflow finds the comment it posted before.
pub fn marker(env: &str) -> String {
    let safe: String = env
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-') {
                c
            } else {
                '_'
            }
        })
        .collect();
    format!("<!-- kelir-plan env={safe} -->")
}

/// Text in a code span, where nothing in it is read as Markdown or HTML and no
/// `@name` is a mention. In a table, a `|` would end the cell.
fn code(text: &str) -> String {
    let clean: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let clean = clean.replace('|', "\\|");
    let mut longest = 0;
    let mut run = 0;
    for c in clean.chars() {
        run = if c == '`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    let fence = "`".repeat(longest + 1);
    if clean.trim().is_empty() {
        return String::new();
    }
    // A span may not begin or end with a backtick, and one of only spaces is not a span.
    format!("{fence} {clean} {fence}")
}

/// Text as plain words: every character Markdown or HTML gives a meaning is
/// written so that it has none.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            // A character reference for `@` is read back as `@` before a
            // mention is looked for, so the name is parted from it instead, by
            // a space of no width. The same parts `www` from its dot, which
            // would otherwise begin a link.
            '@' => out.push_str("@&#8203;"),
            '.' if out.len() >= 3 && out[out.len() - 3..].eq_ignore_ascii_case("www") => {
                out.push_str("&#8203;.");
            }
            '\\' | '`' | '*' | '_' | '[' | ']' | '(' | ')' | '#' | '|' | '~' | '!' | ':' => {
                out.push('\\');
                out.push(c);
            }
            c if c.is_control() => out.push(' '),
            c => out.push(c),
        }
    }
    out
}

fn name(r: &DefRef) -> String {
    code(&format!("{} {}", r.kind, r.key))
}

/// Text that is kept whole or not at all.
struct Bounded {
    text: String,
    limit: usize,
    /// How much of the limit the closing note may need.
    reserve: usize,
}

impl Bounded {
    fn fits(&self, piece: &str) -> bool {
        self.text.len() + piece.len() + self.reserve <= self.limit
    }

    fn push(&mut self, piece: &str) -> bool {
        let fits = self.fits(piece);
        if fits {
            self.text.push_str(piece);
        }
        fits
    }
}

/// The plan as one comment's Markdown, at most `limit` bytes.
pub fn render(plan: &Plan, subject: &Subject, limit: usize) -> String {
    let retired = plan.count(Verb::Deprecate);
    let live = plan.publish.len() - retired;
    let mut head = String::new();
    let _ = writeln!(head, "{}", marker(subject.env));
    let _ = writeln!(
        head,
        "### Kelir plan: {} {} → {}\n",
        code(subject.plugin_id),
        code(subject.version),
        code(subject.env)
    );
    let deprecated = match retired {
        0 => String::new(),
        n => format!("{n} to deprecate, "),
    };
    let _ = writeln!(
        head,
        "**{} to stage, {live} to go live, {deprecated}{} blocked.** Kelir {}{}.",
        plan.apply.len(),
        plan.blocked.len(),
        code(subject.kelir),
        subject
            .tenant
            .map(|t| format!(", tenant {}", code(t)))
            .unwrap_or_default()
    );
    if !plan.blocked.is_empty() {
        head.push_str("\n**Blocked: nothing is applied or published until this is put right.**\n");
    } else if !plan.has_changes() {
        head.push_str("\nNo change: the tenant already holds this app as it is here.\n");
    }

    let mut out = Bounded {
        text: head,
        limit,
        reserve: 200,
    };
    let mut left_out = 0;

    if !plan.blocked.is_empty() {
        if out.push("\n#### Blocked\n\n| Code | Definition | Why |\n|---|---|---|\n") {
            for b in &plan.blocked {
                let mut why = plain(&b.reason);
                if let Some(c) = &b.kelir_code {
                    let _ = write!(why, " ({})", code(c));
                }
                if let Some(p) = &b.pointer {
                    let _ = write!(why, "<br>at {}", code(&format!("{}#{p}", b.r#ref.path())));
                }
                if let Some(hint) = &b.hint {
                    let _ = write!(why, "<br>Hint: {}", plain(hint));
                }
                let row = format!("| {} | {} | {why} |\n", code(&b.code), name(&b.r#ref));
                if !out.push(&row) {
                    left_out += 1;
                }
            }
        } else {
            left_out += plan.blocked.len();
        }
    }

    let mut section = |title: &str, actions: &[Action], out: &mut Bounded| {
        if actions.is_empty() {
            return;
        }
        let head =
            format!("\n#### {title}\n\n| # | Action | Definition | What |\n|---|---|---|---|\n");
        if !out.push(&head) {
            left_out += actions.len();
            return;
        }
        for a in actions {
            let row = format!(
                "| {} | {} | {} | {} |\n",
                a.seq,
                a.verb.name(),
                name(&a.r),
                code(&a.detail)
            );
            if !out.push(&row) {
                left_out += 1;
            }
        }
    };
    section("Apply (drafts, invisible to users)", &plan.apply, &mut out);
    section("Publish (go live)", &plan.publish[..live], &mut out);
    section("Deprecate (out of use)", &plan.publish[live..], &mut out);

    if !plan.no_op.is_empty() {
        out.push(&format!("\nNo change: {}.\n", unchanged(&plan.no_op)));
    }
    if !plan.warnings.is_empty() {
        let mut list = String::from("\n#### Warnings\n\n");
        for w in &plan.warnings {
            let _ = writeln!(list, "- {}", plain(w));
        }
        if !out.push(&list) {
            left_out += plan.warnings.len();
        }
    }

    // The changes come last and folded: they are the longest part, and the
    // first to go when the plan is too long for a comment.
    let changed: Vec<&Action> = plan.actions().filter(|a| !a.changes.is_empty()).collect();
    let total: usize = changed.iter().map(|a| a.changes.len()).sum();
    let close = "\n</details>\n";
    if total > 0 {
        let open = format!("\n<details><summary>Changes ({total})</summary>\n");
        out.reserve += close.len();
        if out.push(&open) {
            let mut shown = 0;
            'actions: for a in &changed {
                if !out.push(&format!(
                    "\n{} {}, step {}\n\n",
                    a.verb.name(),
                    name(&a.r),
                    a.seq
                )) {
                    break;
                }
                for c in &a.changes {
                    let line = format!(
                        "- {}\n",
                        code(&format!("{} {}  {}", c.op.sign(), c.path, c.summary))
                    );
                    if !out.push(&line) {
                        break 'actions;
                    }
                    shown += 1;
                }
            }
            out.text.push_str(close);
            left_out += total - shown;
        } else {
            left_out += total;
        }
        out.reserve -= close.len();
    }
    if left_out > 0 {
        let _ = write!(
            out.text,
            "\n**{left_out} more line{} did not fit in a comment.** The plan file has all of it.\n",
            if left_out == 1 { "" } else { "s" }
        );
    }
    out.text
}

/// `workflow pr_approval, list mine, menus ×2`.
fn unchanged(refs: &[DefRef]) -> String {
    Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            let of: Vec<&DefRef> = refs.iter().filter(|r| r.kind == kind).collect();
            match of.as_slice() {
                [] => None,
                [one] => Some(code(&format!("{kind} {}", one.key))),
                many => Some(format!("{kind}s ×{}", many.len())),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{Change, Op};
    use crate::plan::Blocked;

    const SUBJECT: Subject = Subject {
        plugin_id: "procurement",
        version: "1.3.0",
        env: "staging",
        kelir: "1.0.2",
        tenant: Some("ACME"),
    };

    fn action(seq: usize, verb: Verb, key: &str, changes: Vec<Change>) -> Action {
        Action {
            seq,
            verb,
            r: DefRef::new(Kind::Form, key),
            pin: None,
            desired_digest: String::new(),
            detail: "r7 PUBLISHED → new draft".into(),
            changes,
            after: Vec::new(),
            replaces: None,
            superseded: false,
        }
    }

    fn change(path: &str, summary: &str) -> Change {
        Change {
            op: Op::Replace,
            path: path.into(),
            summary: summary.into(),
        }
    }

    fn plan() -> Plan {
        Plan {
            apply: vec![action(
                1,
                Verb::Revise,
                "purchase_requisition",
                vec![change("/title", "\"Old\" → \"New\"")],
            )],
            publish: vec![
                action(2, Verb::GoLive, "purchase_requisition", vec![]),
                action(3, Verb::Deprecate, "old_form", vec![]),
            ],
            no_op: vec![DefRef::new(Kind::List, "mine")],
            blocked: Vec::new(),
            warnings: vec!["workflow roles are not checked".into()],
        }
    }

    #[test]
    fn a_plan_reads_as_counts_then_tables_then_folded_changes() {
        let text = render(&plan(), &SUBJECT, LIMIT);
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(lines[0], "<!-- kelir-plan env=staging -->");
        assert_eq!(
            lines[1],
            "### Kelir plan: ` procurement ` ` 1.3.0 ` → ` staging `"
        );
        assert_eq!(
            lines[3],
            "**1 to stage, 1 to go live, 1 to deprecate, 0 blocked.** Kelir ` 1.0.2 `, tenant ` ACME `."
        );
        let order = [
            "#### Apply (drafts, invisible to users)",
            "| 1 | revise | ` form purchase_requisition ` | ` r7 PUBLISHED → new draft ` |",
            "#### Publish (go live)",
            "| 2 | go-live | ` form purchase_requisition ` |",
            "#### Deprecate (out of use)",
            "| 3 | deprecate | ` form old_form ` |",
            "No change: ` list mine `.",
            "- workflow roles are not checked",
            "<details><summary>Changes (1)</summary>",
            "revise ` form purchase_requisition `, step 1",
            "- ` ~ /title  \"Old\" → \"New\" `",
            "</details>",
        ];
        let mut from = 0;
        for piece in order {
            let at = text[from..]
                .find(piece)
                .unwrap_or_else(|| panic!("{piece}\nin\n{text}"));
            from += at + piece.len();
        }
        assert!(!text.contains("Blocked"), "{text}");
    }

    #[test]
    fn a_blocked_plan_says_so_first_with_code_place_and_hint() {
        let mut plan = plan();
        plan.blocked.push(Blocked {
            r#ref: DefRef::new(Kind::Workflow, "pr_approval"),
            code: "KS-PLAN-221".into(),
            reason: "role `BUYER` is not in the tenant".into(),
            pointer: Some("/definition/states/0".into()),
            hint: Some("create it, or fix the code".into()),
            kelir_code: Some("S4".into()),
        });
        let text = render(&plan, &SUBJECT, LIMIT);
        let blocked = text.find("**Blocked: nothing is applied").unwrap();
        assert!(blocked < text.find("#### Apply").unwrap(), "{text}");
        assert!(
            text.contains(
                "| ` KS-PLAN-221 ` | ` workflow pr_approval ` | role \\`BUYER\\` is not in the tenant \
                 (` S4 `)<br>at ` workflows/pr_approval.json#/definition/states/0 `\
                 <br>Hint: create it, or fix the code |"
            ),
            "{text}"
        );
        assert!(text.contains("1 blocked.**"), "{text}");
    }

    #[test]
    fn an_empty_plan_says_there_is_no_change() {
        let plan = Plan {
            apply: vec![],
            publish: vec![],
            no_op: vec![DefRef::new(Kind::List, "a"), DefRef::new(Kind::List, "b")],
            blocked: vec![],
            warnings: vec![],
        };
        let text = render(&plan, &SUBJECT, LIMIT);
        assert!(
            text.contains("No change: the tenant already holds this app"),
            "{text}"
        );
        assert!(text.contains("No change: lists ×2."), "{text}");
        assert!(
            !text.contains("<details>") && !text.contains("####"),
            "{text}"
        );
    }

    /// What a file or a tenant may hold, which a comment must not act on.
    const HOSTILE: &str = "x` @admin WWW.e.example </details><img src=https://e.example/p> [a](https://e.example) | **b**\n# h ``` <!-- c -->";

    #[test]
    fn nothing_from_a_file_or_the_tenant_is_read_as_markdown() {
        let mut plan = plan();
        plan.apply[0].r = DefRef::new(Kind::Form, HOSTILE);
        plan.apply[0].detail = HOSTILE.into();
        plan.apply[0].changes = vec![change(HOSTILE, HOSTILE)];
        plan.no_op = vec![DefRef::new(Kind::Menu, HOSTILE)];
        plan.warnings = vec![HOSTILE.into()];
        plan.blocked.push(Blocked {
            r#ref: DefRef::new(Kind::Workflow, HOSTILE),
            code: HOSTILE.into(),
            reason: HOSTILE.into(),
            pointer: Some(HOSTILE.into()),
            hint: Some(HOSTILE.into()),
            kelir_code: Some(HOSTILE.into()),
        });
        let subject = Subject {
            plugin_id: HOSTILE,
            version: HOSTILE,
            env: HOSTILE,
            kelir: HOSTILE,
            tenant: Some(HOSTILE),
        };
        let text = render(&plan, &subject, LIMIT);

        // Outside code spans, no character of it is left with a meaning.
        let mut outside = String::new();
        let mut rest = text.as_str();
        while let Some(start) = rest.find("```` ") {
            outside.push_str(&rest[..start]);
            let end = rest[start + 5..].find(" ````").expect("the span closes");
            let inside = &rest[start + 5..start + 5 + end];
            assert!(
                !inside.contains("````") && !inside.contains('\n'),
                "{inside}"
            );
            assert!(!inside.replace("\\|", "").contains('|'), "{inside}");
            rest = &rest[start + 5 + end + 5..];
        }
        outside.push_str(rest);
        // The marker is an HTML comment, which is not shown; it is checked
        // below.
        let shown: String = outside
            .lines()
            .filter(|l| !l.starts_with("<!-- kelir-plan "))
            .collect::<Vec<_>>()
            .join("\n");
        for live in [
            "@admin",
            "&#64;",
            "WWW.",
            "<img",
            "</details><img",
            "](https",
            "**b**",
            "<!-- c",
            "x`",
        ] {
            assert!(!shown.contains(live), "`{live}` is live in:\n{shown}");
        }
        // Ours alone: one marker, one folded block, and no line that is a heading of theirs.
        assert_eq!(outside.matches("<!--").count(), 1, "{outside}");
        assert_eq!(outside.matches("<details>").count(), 1, "{outside}");
        assert_eq!(outside.matches("</details>").count(), 1, "{outside}");
        // None of it begins a line, where a heading or an HTML block would start.
        assert!(
            text.lines()
                .all(|l| !l.starts_with("# h") && !l.starts_with("x`")),
            "{text}"
        );
        let marker = text.lines().next().unwrap();
        assert!(marker.starts_with("<!-- kelir-plan env=x___admin_") && marker.ends_with(" -->"));
        assert_eq!(marker.matches('>').count(), 1, "{marker}");
    }

    #[test]
    fn a_long_plan_is_cut_to_the_limit_and_says_how_much_is_left_out() {
        let mut plan = plan();
        plan.apply = (1..=400)
            .map(|n| {
                let changes = (0..20)
                    .map(|i| change(&format!("/definition/components/{i}"), "changed"))
                    .collect();
                action(n, Verb::Revise, &format!("form_{n}"), changes)
            })
            .collect();
        let whole = render(&plan, &SUBJECT, usize::MAX);
        assert!(
            whole.len() > LIMIT && !whole.contains("did not fit"),
            "{}",
            whole.len()
        );

        let text = render(&plan, &SUBJECT, LIMIT);
        assert!(text.len() <= LIMIT, "{}", text.len());
        // Every action is still in its table; it is the changes that give way.
        assert!(text.contains("| 400 | revise | ` form form_400 ` |"));
        assert!(
            text.ends_with("did not fit in a comment.** The plan file has all of it.\n"),
            "{}",
            &text[text.len() - 200..]
        );
        assert_eq!(
            text.matches("<details>").count(),
            text.matches("</details>").count()
        );
        let shown = text.matches("\n- ` ~ /definition").count();
        let left: usize = text
            .rsplit_once("\n**")
            .and_then(|(_, tail)| tail.split(' ').next()?.parse().ok())
            .unwrap();
        assert_eq!(shown + left, 400 * 20);

        // Small enough, and the tables give way too, counted the same.
        let tiny = render(&plan, &SUBJECT, 2_000);
        assert!(tiny.len() <= 2_000, "{}", tiny.len());
        assert!(tiny.contains("did not fit in a comment"), "{tiny}");
        assert!(tiny.contains("**400 to stage"), "{tiny}");
    }
}
