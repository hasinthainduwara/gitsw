mod account;

use std::path::PathBuf;

use account::AccountManager;
use clap::{Parser, Subcommand};
use colored::Colorize;

#[derive(Parser)]
#[command(name = "gitsw", about = "GitHub Account Switcher - Manage multiple GitHub accounts", long_about = None)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(Subcommand)]
enum Command {
    /// Add a new GitHub account
    Add {
        /// Account name (e.g., 'work', 'personal')
        name: String,
        /// GitHub email
        email: String,
        /// GitHub username
        username: String,
        /// Custom SSH key name
        #[arg(long)]
        key_name: Option<String>,
        /// Skip automatically uploading the new key to GitHub via `gh` CLI
        #[arg(long)]
        no_gh: bool,
    },
    /// List all configured accounts
    List,
    /// Switch to a different account
    Switch {
        /// Account name to switch to
        name: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Clone a repository with specific account
    Clone {
        account: String,
        repo_url: String,
        #[arg(long)]
        target: Option<String>,
    },
    /// Show current account in repository
    Current {
        #[arg(long, default_value = ".")]
        path: PathBuf,
    },
    /// Test SSH connection
    Test { name: String },
    /// Remove an account (keeps SSH key files and config entry on disk)
    Remove { name: String },
    /// Install GitHub CLI (gh) so `add` can auto-upload keys
    InstallGh,
    /// Permanently delete an account: SSH keys, SSH config entry, and record
    Delete {
        name: String,
        /// Skip the confirmation prompt
        #[arg(short, long)]
        force: bool,
    },
    /// Convert HTTPS remote to SSH for an account
    FixRemote {
        name: String,
        #[arg(long, default_value = ".")]
        path: PathBuf,
        #[arg(long, default_value = "origin")]
        remote: String,
    },
}

fn main() -> anyhow::Result<()> {
    let cli = Cli::parse();
    let mut manager = AccountManager::new()?;

    match cli.command {
        Some(Command::Add { name, email, username, key_name, no_gh }) => {
            manager.add_account(&name, &email, &username, key_name, no_gh)?;
        }
        Some(Command::List) => manager.list_accounts(),
        Some(Command::Switch { name, path }) => {
            manager.switch_account(&name, &path)?;
        }
        Some(Command::Clone { account, repo_url, target }) => {
            manager.clone_with_account(&account, &repo_url, target)?;
        }
        Some(Command::Current { path }) => manager.current_account(&path)?,
        Some(Command::Test { name }) => {
            manager.test_connection(&name)?;
        }
        Some(Command::Remove { name }) => {
            manager.remove_account(&name)?;
        }
        Some(Command::InstallGh) => manager.setup_gh()?,
        Some(Command::Delete { name, force }) => {
            manager.delete_account(&name, force)?;
        }
        Some(Command::FixRemote { name, path, remote }) => {
            manager.fix_remote(&name, &path, &remote)?;
        }
        None => print_help(),
    }

    Ok(())
}

fn print_help() {
    const COMMANDS: &[(&str, &str)] = &[
        ("add", "Add a new GitHub account"),
        ("list", "List all configured accounts"),
        ("switch", "Switch to a different account"),
        ("clone", "Clone a repository with a specific account"),
        ("current", "Show current account in repository"),
        ("test", "Test SSH connection"),
        ("fix-remote", "Convert HTTPS remote to SSH"),
        ("remove", "Remove an account (keeps SSH keys)"),
        ("delete", "Permanently delete an account and its SSH keys"),
        ("install-gh", "Install GitHub CLI for auto key upload"),
    ];
    let name_width = COMMANDS.iter().map(|(n, _)| n.len()).max().unwrap_or(0);

    println!();
    println!("  {}", "gitsw".cyan().bold());
    println!("  {}", "Manage multiple GitHub accounts with SSH keys and git config".dimmed());
    println!();
    println!("{}", "USAGE".yellow().bold());
    println!("  gitsw <command> [options]");
    println!();
    println!("{}", "COMMANDS".yellow().bold());
    for (name, desc) in COMMANDS {
        let padded = format!("{name:<name_width$}");
        println!("  {}   {desc}", padded.green());
    }
    println!();
    println!(
        "Run {} for options on a specific command.",
        "gitsw <command> --help".blue()
    );
}
