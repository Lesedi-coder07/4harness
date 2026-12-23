//! Decides which shell commands may run without asking.
//!
//! Commands ask by default. Only plain sequences of known read-only programs, reading inside
//! the workspace, are let through. Listing dangerous commands instead does not work: there is
//! always another spelling (`rm -fr`, `git push -f`, `terraform -chdir=x destroy`).

use std::path::Path;

/// Ends the reason for a command whose name says nothing about what it will do. A session-wide
/// grant for such a reason must cover only the identical command.
pub const CAN_RUN_ANYTHING: &str = "can run anything";

/// Programs that run other programs or code given in their arguments.
const RUNNERS: &[&str] = &[
    "sh",
    "bash",
    "zsh",
    "dash",
    "ksh",
    "fish",
    "env",
    "eval",
    "exec",
    "command",
    "builtin",
    "source",
    ".",
    "xargs",
    "nohup",
    "nice",
    "time",
    "timeout",
    "sudo",
    "doas",
    "su",
    "ssh",
    "python",
    "python2",
    "python3",
    "node",
    "deno",
    "bun",
    "perl",
    "ruby",
    "php",
    "lua",
    "awk",
    "gawk",
    "osascript",
    "make",
    "find",
    "npx",
    "docker",
];

pub struct ShellRules<'a> {
    /// Operator-approved command prefixes, such as `cargo test`.
    pub allow: &'a [String],
    pub workspace_root: &'a Path,
    /// The sandbox stops commands from reading secret `.env` files.
    pub secret_files_enforced: bool,
}

#[derive(Debug, PartialEq, Eq)]
pub enum ShellVerdict {
    Safe,
    /// Needs approval, for these reasons.
    Ask(Vec<String>),
    /// Names a secret `.env` file.
    SecretFile(String),
}

/// Whether `name` is a `.env` file that holds secrets rather than documents them.
pub fn is_secret_env_file(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    name == ".env" || (name.starts_with(".env.") && name != ".env.example")
}

pub fn review(command: &str, rules: &ShellRules) -> ShellVerdict {
    let Some(commands) = parse(command) else {
        return ShellVerdict::Ask(vec![format!("shell syntax here {CAN_RUN_ANYTHING}")]);
    };
    let mut reasons = Vec::new();
    for words in &commands {
        if let Some(name) = secret_file_named_in(words) {
            return ShellVerdict::SecretFile(name);
        }
        if operator_allows(words, rules.allow) {
            continue;
        }
        if let Err(reason) = check_command(words, rules) {
            if !reasons.contains(&reason) {
                reasons.push(reason);
            }
        }
    }
    if reasons.is_empty() {
        ShellVerdict::Safe
    } else {
        ShellVerdict::Ask(reasons)
    }
}

#[derive(Debug, Default, Clone)]
struct Word {
    text: String,
    /// Contains an unquoted `*`, `?`, or `[`.
    glob: bool,
    /// Starts with an unquoted `~`.
    tilde: bool,
}

/// Splits `command` into simple commands. Returns `None` for anything whose effect cannot be
/// read off its words: expansions, subshells, redirections to files, background jobs.
fn parse(command: &str) -> Option<Vec<Vec<Word>>> {
    let mut commands = Vec::new();
    let mut words: Vec<Word> = Vec::new();
    let mut word: Option<Word> = None;
    let mut chars = command.chars().peekable();

    while let Some(c) = chars.next() {
        match c {
            ' ' | '\t' => words.extend(word.take()),
            '\n' | ';' | '|' | '&' => {
                words.extend(word.take());
                let doubled = c != '\n' && chars.peek() == Some(&c);
                if doubled {
                    chars.next();
                }
                // `;;` belongs to `case`, a lone `&` starts a background job, and `|&` and
                // `&>` are redirections.
                if (c == ';' && doubled) || (c == '&' && !doubled) || chars.peek() == Some(&'&') {
                    return None;
                }
                if !words.is_empty() {
                    commands.push(std::mem::take(&mut words));
                }
            }
            '>' => {
                // Only discarding output or merging stderr into stdout is harmless.
                let fd = match word.take() {
                    None => String::new(),
                    Some(w) => w.text,
                };
                if !matches!(fd.as_str(), "" | "1" | "2") {
                    return None;
                }
                let mut target = String::new();
                if chars.peek() == Some(&' ') {
                    chars.next();
                }
                while let Some(&n) = chars.peek() {
                    if matches!(n, ' ' | '\t' | '\n' | ';' | '|') {
                        break;
                    }
                    target.push(n);
                    chars.next();
                }
                if !(target == "/dev/null" || (fd == "2" && target == "&1")) {
                    return None;
                }
            }
            '$' | '`' | '(' | ')' | '{' | '}' | '<' | '\r' => return None,
            '#' if word.is_none() => return None,
            '\'' => {
                let word = word.get_or_insert_with(Word::default);
                loop {
                    match chars.next()? {
                        '\'' => break,
                        q => word.text.push(q),
                    }
                }
            }
            '"' => {
                let word = word.get_or_insert_with(Word::default);
                loop {
                    match chars.next()? {
                        '"' => break,
                        '$' | '`' => return None,
                        '\\' => match chars.next()? {
                            e @ ('"' | '\\' | '$' | '`') => word.text.push(e),
                            '\n' => {}
                            other => word.text.extend(['\\', other]),
                        },
                        q => word.text.push(q),
                    }
                }
            }
            '\\' => match chars.next()? {
                '\n' => {}
                e => word.get_or_insert_with(Word::default).text.push(e),
            },
            _ => {
                let started = word.is_some();
                let word = word.get_or_insert_with(Word::default);
                word.glob |= matches!(c, '*' | '?' | '[');
                word.tilde |= c == '~' && !started;
                word.text.push(c);
            }
        }
    }
    words.extend(word.take());
    if !words.is_empty() {
        commands.push(words);
    }
    Some(commands)
}

fn secret_file_named_in(words: &[Word]) -> Option<String> {
    if matches!(words[0].text.as_str(), "echo" | "printf") {
        return None;
    }
    words[1..]
        .iter()
        .filter(|w| !w.text.starts_with("--exclude"))
        .flat_map(|w| w.text.split(['/', ':', '=']))
        .find(|part| is_secret_env_file(part))
        .map(ToOwned::to_owned)
}

fn operator_allows(words: &[Word], allow: &[String]) -> bool {
    allow.iter().any(|prefix| {
        let prefix: Vec<&str> = prefix.split_whitespace().collect();
        !prefix.is_empty()
            && prefix.len() <= words.len()
            && prefix.iter().zip(words).all(|(p, w)| *p == w.text)
    })
}

/// `Err` holds the reason to ask.
fn check_command(words: &[Word], rules: &ShellRules) -> Result<(), String> {
    let program = words[0].text.as_str();
    let args = &words[1..];
    let texts: Vec<&str> = args.iter().map(|w| w.text.as_str()).collect();

    if words[0].glob || words[0].tilde || !is_read_only(program, &texts) {
        return Err(unknown_command(program, &texts));
    }
    if matches!(program, "echo" | "printf") && !args.iter().any(|w| w.glob || w.tilde) {
        return Ok(());
    }

    for word in args {
        if leaves_workspace(word, rules.workspace_root) {
            return Err(format!("`{program}` may read outside the workspace"));
        }
        // A leading wildcard can expand to a file named like an option.
        if word.glob && (word.text.starts_with(['*', '?', '[']) || !rules.secret_files_enforced) {
            return Err(format!("`{program}` is given a wildcard"));
        }
    }
    let recursive_grep = program.ends_with("grep")
        && texts.iter().any(|a| {
            a.starts_with("--r")
                || a.starts_with("--d")
                || (is_short_flags(a) && a.contains(['r', 'R', 'd']))
        });
    if recursive_grep && !rules.secret_files_enforced {
        return Err(format!("recursive `{program}` may read secret files"));
    }
    Ok(())
}

fn unknown_command(program: &str, args: &[&str]) -> String {
    let is_name = |s: &str| {
        !s.is_empty()
            && s.chars()
                .all(|c| c.is_ascii_alphanumeric() || "-_:".contains(c))
    };
    // Paths, assignments, and the like: the name alone does not say what this does.
    if !is_name(program) || RUNNERS.contains(&program) {
        let shown: String = program.chars().take(60).collect();
        return format!("`{shown}` {CAN_RUN_ANYTHING}");
    }
    // Name the subcommand, so a session-wide grant for `git commit` does not cover `git push`.
    match args.first() {
        Some(sub) if is_name(sub) && !sub.starts_with('-') => {
            format!("`{program} {sub}` is not on the known-safe list")
        }
        Some(flag) if flag.starts_with('-') && has_subcommands(program) => {
            format!("`{program} {flag}` {CAN_RUN_ANYTHING}")
        }
        _ => format!("`{program}` is not on the known-safe list"),
    }
}

/// Options before the subcommand hide which one it is.
fn has_subcommands(program: &str) -> bool {
    matches!(
        program,
        "git"
            | "gh"
            | "npm"
            | "pnpm"
            | "yarn"
            | "cargo"
            | "go"
            | "kubectl"
            | "helm"
            | "terraform"
            | "tofu"
            | "aws"
            | "az"
            | "gcloud"
            | "brew"
            | "pip"
            | "pip3"
            | "uv"
    )
}

fn leaves_workspace(word: &Word, workspace_root: &Path) -> bool {
    let text = word.text.as_str();
    if text.starts_with('-') {
        // An option with a path attached, such as `-f/etc/passwd` or `--file=/etc/passwd`.
        return text.contains('/') || text.contains("..") || text.contains('~');
    }
    let path = Path::new(text);
    word.tilde
        || text.split('/').any(|part| part == "..")
        || (path.is_absolute() && text != "/dev/null" && !path.starts_with(workspace_root))
}

fn is_short_flags(arg: &str) -> bool {
    arg.starts_with('-') && !arg.starts_with("--")
}

/// Whether running `program` with `args` can only read files and print.
fn is_read_only(program: &str, args: &[&str]) -> bool {
    match program {
        "ls" | "cat" | "head" | "tail" | "wc" | "pwd" | "echo" | "printf" | "cut" | "tr" | "nl"
        | "stat" | "basename" | "dirname" | "which" | "true" | "false" | "cmp" | "diff" | "du"
        | "df" | "cd" | "test" | "[" | "grep" | "egrep" | "fgrep" | "sleep" | "uname"
        | "shasum" | "sha256sum" => true,
        // Everything else `sort` accepts can write a file or run a program.
        "sort" => args.iter().filter(|a| a.starts_with('-')).all(|a| {
            a.starts_with("-k")
                || a.starts_with("-t")
                || (is_short_flags(a) && a[1..].chars().all(|c| "bdfghiMnrRsuVz".contains(c)))
        }),
        // A second file is where `uniq` writes.
        "uniq" => {
            args.iter()
                .all(|a| !a.starts_with('-') || matches!(*a, "-c" | "-d" | "-i" | "-u"))
                && args.iter().filter(|a| !a.starts_with('-')).count() <= 1
        }
        "rg" => !args
            .iter()
            .any(|a| a.starts_with("--pre") || a.starts_with("--hostname-bin")),
        "find" => !args.iter().any(|a| {
            ["-exec", "-ok", "-delete", "-fprint", "-fls"]
                .iter()
                .any(|bad| a.starts_with(bad))
        }),
        // Only printing line ranges: `sed -n '10,20p' file`.
        "sed" => match args {
            ["-n", script, files @ ..] => {
                let range = script.strip_suffix('p').unwrap_or("");
                !range.is_empty()
                    && range
                        .chars()
                        .all(|c| c.is_ascii_digit() || ",$".contains(c))
                    && !files.iter().any(|f| f.starts_with('-'))
            }
            _ => false,
        },
        "git" => match args {
            ["branch", rest @ ..] => rest.iter().all(|a| {
                matches!(
                    *a,
                    "-a" | "-r" | "-v" | "-vv" | "--all" | "--show-current" | "--list"
                )
            }),
            ["status" | "diff" | "log" | "show" | "ls-files" | "ls-tree" | "blame" | "rev-parse"
            | "describe", rest @ ..] => {
                // `--output` writes a file; `--ext-diff` and `--textconv` run configured
                // programs. Git also accepts any unambiguous prefix of these.
                !rest.iter().any(|a| {
                    (a.starts_with("--o") && !a.starts_with("--oneline"))
                        || a.starts_with("--ext")
                        || a.starts_with("--te")
                })
            }
            _ => false,
        },
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn check(command: &str, enforced: bool) -> ShellVerdict {
        let allow = ["cargo test".to_string()];
        review(
            command,
            &ShellRules {
                allow: &allow,
                workspace_root: Path::new("/ws"),
                secret_files_enforced: enforced,
            },
        )
    }

    #[test]
    fn plain_reads_run_without_asking() {
        for command in [
            "ls -la src",
            "cat src/main.rs | head -20",
            "cd crates && ls",
            "grep -n 'fn main' src/main.rs; wc -l src/main.rs",
            "rg TODO src 2>/dev/null",
            "find . -name '*.rs' 2>&1 | sort -rn | uniq -c",
            "sed -n '10,20p' src/lib.rs",
            "git status --short && git log --oneline -5",
            "git diff HEAD~1 -- src/lib.rs",
            "git branch -vv",
            "cat /ws/README.md",
            "echo '$HOME `x` > y'",
            "cat .env.example",
            "cargo test --workspace",
            "ls src/*.rs",
            "grep -rn TODO src",
        ] {
            assert_eq!(check(command, true), ShellVerdict::Safe, "{command}");
        }
    }

    #[test]
    fn everything_else_asks() {
        for command in [
            // Spellings that slipped past the old deny patterns.
            "rm -fr build",
            "rm -r -f build",
            "git push -f",
            "terraform -chdir=infra destroy",
            "kubectl -n prod delete pod x",
            "find . -name x -delete",
            "find . -name x -exec rm {} +",
            // Hiding a command behind shell syntax.
            "ls $(rm x)",
            "ls `rm x`",
            "echo \"$(rm x)\"",
            "ls; rm x",
            "ls\nrm x",
            "ls & rm x",
            "ls |& rm x",
            "ls || rm x",
            "(rm x)",
            "{ rm x; }",
            "X=1 rm x",
            "l\\s; r\\m x",
            "'rm' x",
            "/bin/rm x",
            "if true; then rm x; fi",
            "cat <(rm x)",
            "eval 'rm x'",
            // Writing through a reader.
            "echo x > file",
            "echo x >file",
            "ls 2>file",
            "ls &>file",
            "ls >&file",
            "ls >/dev/null2",
            "cat a >> b",
            "sort -o out in",
            "sort -ro out in",
            "sort --outp=x in",
            "sort --compress-program=x in",
            "uniq in out",
            "sed -i s/a/b/ f",
            "sed -n 'w out' f",
            "sed -n 1p -i f",
            "git diff --output=x",
            "git diff --outp=x",
            "git log --ext-diff",
            "git -c core.pager=x log",
            "git branch -D main",
            "rg --pre x y",
            // Reading outside the workspace.
            "cat /etc/passwd",
            "cat ~/.netrc",
            "cat ../secret",
            "cat src/../../secret",
            "grep -f/etc/passwd x",
            "cd /; cat etc/passwd",
            "cat /wsx/file",
            // A file named `-delete` would become an option.
            "find *",
            "cargo publish",
            "cargo testx",
        ] {
            assert!(
                matches!(check(command, true), ShellVerdict::Ask(_)),
                "{command}"
            );
        }
    }

    #[test]
    fn secret_env_files_are_recognized() {
        for command in [
            "cat .env",
            "cat config/.env.local",
            "cat '.e'nv",
            "cat .ENV",
            "git show HEAD:.env",
            "python3 read.py .env",
            "grep x --file=.env",
        ] {
            assert!(
                matches!(check(command, false), ShellVerdict::SecretFile(_)),
                "{command}"
            );
        }
        // Without an OS sandbox, commands that could reach one indirectly ask.
        for command in ["cat .e*", "grep -r PASS .", "grep -nR PASS ."] {
            assert!(matches!(check(command, false), ShellVerdict::Ask(_)));
        }
        assert_eq!(check("grep --exclude=.env x y", false), ShellVerdict::Safe);
    }

    #[test]
    fn reasons_name_the_subcommand_or_warn_that_anything_goes() {
        let reason = |command: &str| match check(command, true) {
            ShellVerdict::Ask(reasons) => reasons.join("; "),
            other => panic!("{command}: {other:?}"),
        };
        assert_eq!(
            reason("git commit -m x && npm install"),
            "`git commit` is not on the known-safe list; `npm install` is not on the known-safe list"
        );
        for command in [
            "python3 x.py",
            "./run.sh",
            "A=1 ls",
            "git -C x push",
            "echo $X",
        ] {
            assert!(reason(command).ends_with(CAN_RUN_ANYTHING), "{command}");
        }
    }
}
