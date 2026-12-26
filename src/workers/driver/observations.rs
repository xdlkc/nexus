//! Public, replayable observations derived from the existing harness logs.
//! Never forward a raw title (it may contain a whole shell command), tool
//! arguments, output, launch prompt, or model message.

use super::WorkerTraceStep;
use serde::Serialize;
use serde_json::Value;

/// Only these fixed labels can be used to learn from a command result.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum CommandFamily {
    Check(&'static str),
    InstallWeb,
    Push,
    CreatePr,
}

#[derive(Debug, Serialize)]
pub struct TraceDelta {
    /// Byte immediately following the record's newline, scoped to one assignment.
    pub cursor: u64,
    pub assignment_id: String,
    pub at: String,
    pub kind: &'static str,
    pub tool: Option<String>,
    pub path: Option<String>,
    pub exit_code: Option<i64>,
    pub title: String,
    #[serde(skip)]
    pub(crate) family: Option<CommandFamily>,
}

impl TraceDelta {
    pub fn from_step(step: &WorkerTraceStep, cursor: u64) -> Option<Self> {
        let mut delta = Self {
            cursor,
            assignment_id: step.assignment_id.clone(),
            at: step.at.clone(),
            kind: "tool_execution",
            tool: None,
            path: None,
            exit_code: None,
            title: String::new(),
            family: None,
        };
        match step.kind.as_str() {
            "tool_call" | "tool_result" => delta.describe_tool(step),
            "usage" => {
                delta.kind = "usage";
                let usage = json(&step.detail);
                delta.title = match (
                    usage["input_tokens"].as_u64(),
                    usage["output_tokens"].as_u64(),
                ) {
                    (Some(input), Some(output)) => {
                        format!("Token 用量 · 输入 {input} · 输出 {output}")
                    }
                    _ => match usage["total_tokens"].as_u64() {
                        Some(total) => format!("Token 用量 · {total}"),
                        None => "Token 用量".into(),
                    },
                };
            }
            "finish" | "error" => {
                delta.kind = "terminal";
                delta.exit_code = number_after(&step.title, "code=Some(");
                delta.title = if step.kind == "error" {
                    "Worker 执行异常"
                } else {
                    "Worker 执行结束"
                }
                .into();
            }
            _ => return None,
        }
        Some(delta)
    }

    fn describe_tool(&mut self, step: &WorkerTraceStep) {
        let started = step.kind == "tool_call";
        let title = step.title.as_str();
        let verb = if started {
            "开始执行"
        } else {
            "执行结束"
        };

        // Codex puts the command and exit status in the title. Its detail on
        // completion is arbitrary stdout, even when it happens to be JSON.
        if let Some(command) = title.strip_prefix("开始执行命令: ") {
            self.command(command, verb);
        } else if let Some(rest) = title.strip_prefix("命令执行完成 (exit=") {
            self.exit_code = number_after(title, "exit=");
            self.command(rest.split_once("): ").map_or("", |(_, cmd)| cmd), verb);
        } else if let Some(command) = title.strip_prefix("命令结果: ") {
            let result = json(&step.detail);
            let label = if result["backgrounded"] == true || result["running"] == true {
                "后台运行"
            } else if result.get("error").is_some() {
                "执行失败"
            } else {
                self.exit_code = result["exit_code"].as_i64();
                verb
            };
            self.command(command, label);
        } else if title == "文件变更 (file_change)" {
            let item = json(&step.detail);
            self.kind = "file_change";
            self.tool = Some("apply_patch".into());
            let paths: Vec<_> = item["changes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(file_path)
                .collect();
            self.path = paths
                .first()
                .copied()
                .or_else(|| file_path(&item))
                .map(str::to_owned);
            self.title = if paths.len() > 1 {
                format!("文件变更 · {}", paths.join(" · "))
            } else {
                "文件变更".into()
            };
        } else {
            // pi-native and agy record tool names separately from the arguments.
            let name = title
                .strip_prefix("调用工具: ")
                .or_else(|| title.strip_prefix("工具完成: "))
                .unwrap_or_default();
            if !name.is_empty()
                && name.len() <= 96
                && name
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"_-.".contains(&b))
            {
                self.tool = Some(name.to_owned());
            }
            self.title = verb.into();
            if started {
                let args = json(&step.detail);
                match name {
                    "run_command" | "bash" | "Bash" | "shell" => {
                        let command = args["command"]
                            .as_str()
                            .or_else(|| args["CommandLine"].as_str());
                        self.command(command.unwrap_or(""), verb);
                    }
                    "write_file"
                    | "edit_file"
                    | "write_to_file"
                    | "replace_file_content"
                    | "multi_replace_file_content"
                    | "apply_patch"
                    | "Edit"
                    | "Write" => {
                        self.kind = "file_change";
                        self.path = file_path(&args).map(str::to_owned);
                        self.title = "开始修改文件".into();
                    }
                    "read_file" | "view_file" | "Read" => {
                        self.path = file_path(&args).map(str::to_owned);
                    }
                    _ => {}
                }
            }
        }
    }

    fn command(&mut self, command: &str, verb: &str) {
        self.tool.get_or_insert_with(|| "run_command".into());
        let check = verification_label(command);
        if self.exit_code.is_some() {
            self.family = completed_family(command, check);
        }
        if let Some(check) = check {
            self.kind = "verification";
            self.title = format!("{verb} · {check}");
        } else {
            self.title = verb.into();
        }
    }
}

fn command_body(command: &str) -> &str {
    let mut cmd = command.trim_start();
    while let Some((word, rest)) = cmd.split_once(' ')
        && (word.contains('=')
            || matches!(
                word.rsplit('/').next().unwrap_or_default(),
                "sh" | "bash" | "zsh" | "-lc" | "-c" | "npx" | "python" | "python3" | "-m"
            ))
    {
        cmd = rest.trim_start().trim_start_matches(['\'', '"']);
    }
    cmd
}

// A stream badge can describe one part of a pipeline. For a lesson we must
// also be able to attribute the exit status to that particular command.
fn completed_family(command: &str, check: Option<&'static str>) -> Option<CommandFamily> {
    use CommandFamily::*;
    let cmd = command_body(command)
        .trim_end()
        .trim_end_matches(['\'', '"']);
    let web = cmd.strip_prefix("cd web && ");
    let cmd = web.unwrap_or(cmd).trim_start();
    if cmd.contains([';', '&', '|', '(', '\n', '`']) {
        return None;
    }
    let mut words = cmd.split_ascii_whitespace();
    let first = words.next()?;
    let second = words.next();
    if words
        .clone()
        .any(|arg| arg == "--dry-run" || (arg == "-n" && first == "git"))
    {
        return None;
    }
    let third = words.next();
    match (first, second, third) {
        ("git", Some("push"), _) => Some(Push),
        ("gh" | "gh-agent", Some("pr"), Some("create")) => Some(CreatePr),
        ("npm", Some("ci" | "install"), _) => Some(InstallWeb),
        ("cargo", Some("test"), Some("--locked")) => Some(Check("cargo test --locked")),
        ("cargo", Some("test"), Some("--workspace")) => Some(Check("cargo test --workspace")),
        ("npm", Some("run"), Some("build")) if web.is_some() => {
            Some(Check("cd web && npm run build"))
        }
        ("npm", Some("test"), _) if web.is_some() => Some(Check("cd web && npm test")),
        _ => check.map(Check),
    }
}

// Match the start of a command, including shell wrappers and chained checks.
// Only fixed labels go to the browser, never flags, scripts or environment values.
fn verification_label(command: &str) -> Option<&'static str> {
    const CHECKS: &[&str] = &[
        "cargo test",
        "cargo check",
        "cargo clippy",
        "cargo build",
        "npm test",
        "npm run test",
        "npm run build",
        "npm run lint",
        "pnpm test",
        "yarn test",
        "node --test",
        "pytest",
        "unittest",
        "go test",
        "make test",
        "vitest",
        "jest",
    ];
    command.split([';', '&', '|', '(', '\n']).find_map(|part| {
        let cmd = command_body(part);
        CHECKS.iter().copied().find(|check| {
            cmd.strip_prefix(check).is_some_and(|suffix| {
                suffix.is_empty() || suffix.starts_with([' ', '\t', '\'', '"', ')'])
            })
        })
    })
}

fn json(detail: &str) -> Value {
    serde_json::from_str(detail).unwrap_or(Value::Null)
}

fn file_path(value: &Value) -> Option<&str> {
    ["path", "file_path", "TargetFile", "AbsolutePath"]
        .iter()
        .find_map(|key| value[key].as_str())
        .filter(|path| !path.is_empty() && !path.chars().any(char::is_control))
}

fn number_after(title: &str, marker: &str) -> Option<i64> {
    title.split_once(marker)?.1.split_once(')')?.0.parse().ok()
}
