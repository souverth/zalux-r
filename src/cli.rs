//! Giao diện dòng lệnh nhẹ (`zalux-r cli <subcommand>`) để điều khiển hồ sơ Zalux
//! đang chạy từ terminal hoặc các launcher như Look, Raycast, Alfred…
//!
//! Chạy thuần trên cơ chế IPC single-instance và registry hồ sơ sẵn có — không mở
//! cửa sổ GUI, không chạm vào dữ liệu mật khẩu/cookie, hỗ trợ Windows, macOS và Linux.

use serde::Serialize;

use crate::system::single_instance::{
    ProfileIpcCmd, send_command_to_profile, send_open_thread_to_profile,
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CliCommand {
    Show,
    Quit,
    Open { thread_id: String },
    Status { json: bool },
    Help,
}

#[derive(Debug, Serialize)]
struct ProfileStatusJson {
    id: String,
    display_name: String,
    running: bool,
    pid: Option<u32>,
    unread: u32,
    in_call: bool,
}

/// Phân tích đối số sau `argv[0]`. Trả `Some(cmd)` khi người dùng gọi `zalux-r cli ...`,
/// `None` khi khởi chạy bình thường ở chế độ GUI.
pub fn parse_args<I, S>(args: I) -> Option<Result<CliCommand, String>>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut iter = args.into_iter().map(|a| a.as_ref().to_string());
    let first = iter.next()?;
    if first != "cli" {
        return None;
    }

    let sub = iter.next().unwrap_or_else(|| "help".to_string());
    let rest: Vec<String> = iter.collect();
    Some(match sub.as_str() {
        "show" | "focus" | "s" => Ok(CliCommand::Show),
        "quit" | "stop" | "q" => Ok(CliCommand::Quit),
        "open" | "o" => match rest.first() {
            Some(id) if !id.trim().is_empty() && !id.starts_with('-') => Ok(CliCommand::Open {
                thread_id: id.trim().to_string(),
            }),
            _ => Err("Thiếu <id>. Ví dụ: `zalux-r cli open 123456789`".to_string()),
        },
        "status" | "st" => {
            let json = rest.iter().any(|a| a == "--json");
            Ok(CliCommand::Status { json })
        }
        "help" | "h" | "-h" | "--help" => Ok(CliCommand::Help),
        other => Err(format!(
            "Lệnh CLI không hợp lệ: '{other}'. Chạy `zalux-r cli help` để xem hướng dẫn."
        )),
    })
}

fn print_help() {
    println!(
        "\
zalux-r cli — điều khiển Zalux đang chạy

CÁCH DÙNG:
  zalux-r cli show|s [--profile <id>]   Đưa cửa sổ Zalux lên trước
  zalux-r cli open|o <id>               Mở thẳng một cuộc trò chuyện/nhóm
  zalux-r cli status|st [--json]        Xem trạng thái các hồ sơ (PID, chưa đọc, đang gọi)
  zalux-r cli quit|q [--profile <id>]   Đóng tiến trình Zalux đang chạy
  zalux-r cli help|h                    Hiển thị hướng dẫn này"
    );
}

fn run_status(json: bool) -> i32 {
    let root = match zalo_app::root_data_dir() {
        Ok(dir) => dir,
        Err(err) => {
            eprintln!("Zalux: không đọc được thư mục dữ liệu: {err}");
            return 1;
        }
    };
    let registry = zalo_app::profile::load_registry(&root);
    let live_statuses = zalo_app::profile::list_live_statuses(&root);
    let statuses: Vec<ProfileStatusJson> = registry
        .profiles
        .into_iter()
        .map(|entry| {
            let rt = live_statuses.iter().find(|s| s.profile_id == entry.id);
            let running = rt.is_some_and(|s| s.pid > 0);
            ProfileStatusJson {
                id: entry.id,
                display_name: if entry.display_name.is_empty() {
                    rt.map(|s| s.display_name.clone()).unwrap_or_default()
                } else {
                    entry.display_name
                },
                running,
                pid: rt.map(|s| s.pid).filter(|&p| p > 0),
                unread: rt.map(|s| s.unread).unwrap_or(0),
                in_call: rt.is_some_and(|s| s.in_call),
            }
        })
        .collect();

    if json {
        match serde_json::to_string_pretty(&statuses) {
            Ok(text) => println!("{text}"),
            Err(err) => {
                eprintln!("Zalux: lỗi serialize JSON: {err}");
                return 1;
            }
        }
    } else if statuses.is_empty() {
        println!("Chưa có hồ sơ Zalux nào.");
    } else {
        for s in &statuses {
            let name = if s.display_name.is_empty() {
                "-"
            } else {
                &s.display_name
            };
            let state = match s.pid {
                Some(pid) => format!("đang chạy (pid {pid})"),
                None => "đã tắt".to_string(),
            };
            println!(
                "{}  {}  {}  unread={}  in_call={}",
                s.id, name, state, s.unread, s.in_call
            );
        }
    }
    0
}

/// Kiểm tra `std::env::args()` và thực thi ngay nếu là lời gọi `zalux-r cli ...`.
/// Trả `Some(exit_code)` để `main()` thoát sớm mà không khởi động GPUI.
pub fn maybe_run_from_args() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let parsed = parse_args(args)?;
    let cmd = match parsed {
        Ok(cmd) => cmd,
        Err(msg) => {
            eprintln!("Zalux: {msg}");
            return Some(2);
        }
    };

    let profile_id = zalo_app::profile::active_profile_id();
    let code = match cmd {
        CliCommand::Help => {
            print_help();
            0
        }
        CliCommand::Show => {
            if send_command_to_profile(profile_id, ProfileIpcCmd::Show) {
                0
            } else {
                eprintln!("Zalux: hồ sơ '{profile_id}' chưa chạy.");
                1
            }
        }
        CliCommand::Open { thread_id } => {
            if send_open_thread_to_profile(profile_id, &thread_id) {
                0
            } else {
                eprintln!("Zalux: không mở được hội thoại '{thread_id}' (hồ sơ '{profile_id}' chưa chạy hoặc id không hợp lệ).");
                1
            }
        }
        CliCommand::Quit => {
            if send_command_to_profile(profile_id, ProfileIpcCmd::Quit) {
                0
            } else {
                eprintln!("Zalux: hồ sơ '{profile_id}' chưa chạy.");
                1
            }
        }
        CliCommand::Status { json } => run_status(json),
    };
    Some(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_args_ignores_gui_launches() {
        assert_eq!(parse_args(Vec::<String>::new()), None);
        assert_eq!(parse_args(["--minimized"]), None);
        assert_eq!(parse_args(["--profile", "work"]), None);
    }

    #[test]
    fn parse_args_handles_cli_subcommands() {
        assert_eq!(parse_args(["cli", "show"]), Some(Ok(CliCommand::Show)));
        assert_eq!(parse_args(["cli", "focus"]), Some(Ok(CliCommand::Show)));
        assert_eq!(parse_args(["cli", "quit"]), Some(Ok(CliCommand::Quit)));
        assert_eq!(parse_args(["cli", "stop"]), Some(Ok(CliCommand::Quit)));
        assert_eq!(
            parse_args(["cli", "open", "123456789"]),
            Some(Ok(CliCommand::Open {
                thread_id: "123456789".to_string()
            }))
        );
        assert!(matches!(parse_args(["cli", "open"]), Some(Err(_))));
        assert_eq!(
            parse_args(["cli", "status"]),
            Some(Ok(CliCommand::Status { json: false }))
        );
        assert_eq!(
            parse_args(["cli", "status", "--json"]),
            Some(Ok(CliCommand::Status { json: true }))
        );
        assert_eq!(parse_args(["cli"]), Some(Ok(CliCommand::Help)));
        assert_eq!(parse_args(["cli", "--help"]), Some(Ok(CliCommand::Help)));
        assert!(matches!(parse_args(["cli", "unknown"]), Some(Err(_))));
    }
}
