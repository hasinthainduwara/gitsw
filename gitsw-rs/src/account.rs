use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use colored::Colorize;
use comfy_table::{presets::UTF8_FULL, Cell, Color as TableColor, Table};
use indicatif::{ProgressBar, ProgressStyle};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Account {
    pub email: String,
    pub username: String,
    pub key_name: String,
    pub host_alias: String,
}

pub struct AccountManager {
    pub ssh_dir: PathBuf,
    pub config_file: PathBuf,
    pub ssh_config: PathBuf,
    pub accounts: BTreeMap<String, Account>,
}

fn spinner(msg: &str) -> ProgressBar {
    let pb = ProgressBar::new_spinner();
    pb.set_style(
        ProgressStyle::with_template("{spinner:.blue} {msg}")
            .unwrap()
            .tick_chars("⠋⠙⠹⠸⠼⠴⠦⠧⠇⠏"),
    );
    pb.enable_steady_tick(Duration::from_millis(80));
    pb.set_message(msg.to_string());
    pb
}

impl AccountManager {
    pub fn new() -> Result<Self> {
        let home = dirs::home_dir().context("Could not determine home directory")?;
        let ssh_dir = home.join(".ssh");
        let config_file = home.join(".github_accounts.json");
        let ssh_config = ssh_dir.join("config");

        let accounts = if config_file.exists() {
            match fs::read_to_string(&config_file) {
                Ok(content) => match serde_json::from_str(&content) {
                    Ok(map) => map,
                    Err(e) => {
                        println!("{}", format!("Error: Config file corrupted: {e}. Starting with empty accounts.").red());
                        BTreeMap::new()
                    }
                },
                Err(e) => {
                    println!("{}", format!("Error loading config file: {e}").red());
                    BTreeMap::new()
                }
            }
        } else {
            BTreeMap::new()
        };

        Ok(Self {
            ssh_dir,
            config_file,
            ssh_config,
            accounts,
        })
    }

    fn save_accounts(&self) -> Result<()> {
        let json = serde_json::to_string_pretty(&self.accounts)?;
        fs::write(&self.config_file, json).context("Error saving accounts to file")?;
        Ok(())
    }

    fn validate_email(email: &str) -> bool {
        let Some((local, domain)) = email.split_once('@') else {
            return false;
        };
        if local.is_empty() || domain.is_empty() {
            return false;
        }
        let local_ok = local
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || ".-_%+".contains(c));
        if !local_ok {
            return false;
        }
        let Some((host, tld)) = domain.rsplit_once('.') else {
            return false;
        };
        if host.is_empty() || tld.len() < 2 {
            return false;
        }
        let host_ok = host
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-');
        let tld_ok = tld.chars().all(|c| c.is_ascii_alphabetic());
        host_ok && tld_ok
    }

    fn validate_name(name: &str) -> bool {
        !name.is_empty()
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    }

    pub fn add_account(
        &mut self,
        name: &str,
        email: &str,
        username: &str,
        key_name: Option<String>,
        skip_gh: bool,
    ) -> Result<bool> {
        if !Self::validate_name(name) {
            println!(
                "{}",
                "Error: Invalid account name. Use only alphanumeric characters, underscores, and hyphens.".red()
            );
            return Ok(false);
        }
        if !Self::validate_email(email) {
            println!("{}", "Error: Invalid email format.".red());
            return Ok(false);
        }
        if username.is_empty() {
            println!("{}", "Error: Username cannot be empty.".red());
            return Ok(false);
        }
        if self.accounts.contains_key(name) {
            println!("{}", format!("Error: Account '{name}' already exists").red());
            return Ok(false);
        }

        let key_name = key_name.unwrap_or_else(|| format!("id_ed25519_{name}"));
        let key_path = self.ssh_dir.join(&key_name);
        let pub_key_path = PathBuf::from(format!("{}.pub", key_path.display()));
        let key_was_generated = !key_path.exists();

        if key_was_generated {
            println!("\n{}", format!("Generating SSH key: {key_name}").blue().bold());
            fs::create_dir_all(&self.ssh_dir).ok();
            let pb = spinner("Generating SSH key...");
            let output = Command::new("ssh-keygen")
                .args(["-t", "ed25519", "-C", email, "-f"])
                .arg(&key_path)
                .args(["-N", ""])
                .output();
            pb.finish_and_clear();
            match output {
                Ok(o) if o.status.success() => {
                    println!("{}", format!("✓ SSH key generated: {}", key_path.display()).green());
                }
                Ok(o) => {
                    let stderr = String::from_utf8_lossy(&o.stderr);
                    println!("{}", format!("Error generating SSH key: {stderr}").red());
                    return Ok(false);
                }
                Err(e) => {
                    println!("{}", format!("Error generating SSH key: {e}").red());
                    return Ok(false);
                }
            }

            set_key_permissions(&key_path);
        }

        println!("{}", "Adding key to SSH agent...".blue().bold());
        let pb = spinner("Adding key to SSH agent...");
        let added = Command::new("ssh-add").arg(&key_path).output();
        pb.finish_and_clear();
        match added {
            Ok(o) if o.status.success() => println!("{}", "✓ Key added to SSH agent".green()),
            _ => println!(
                "{}",
                "Warning: Could not add key to SSH agent. Try: eval \"$(ssh-agent -s)\"".yellow()
            ),
        }

        let account = Account {
            email: email.to_string(),
            username: username.to_string(),
            key_name: key_name.clone(),
            host_alias: format!("github.com-{name}"),
        };
        self.accounts.insert(name.to_string(), account);
        self.save_accounts()?;
        self.update_ssh_config(name)?;

        // Every new profile gets its own gh auth login pass, so the right
        // GitHub account is logged in before we try to upload its key.
        let mut gh_available = !skip_gh && gh_present();
        if !skip_gh && !gh_available {
            if prompt_yes_no(
                "GitHub CLI (gh) is not installed. Install it now so this key can be uploaded to GitHub automatically? [y/N] ",
            ) {
                gh_available = install_gh_cli();
                if gh_available {
                    println!("{}", "✓ GitHub CLI installed".green());
                }
            }
        }
        if gh_available {
            println!(
                "{}",
                format!("Launching `gh auth login` for '{name}' (@{username}) — follow the prompts...").blue()
            );
            if !run_gh_auth_login_interactive() {
                println!(
                    "{}",
                    "gh auth login did not complete; skipping automatic upload.".yellow()
                );
                gh_available = false;
            }
        }
        let gh_uploaded = gh_available && upload_ssh_key_via_gh(&pub_key_path, username, &key_name);

        println!("\n{}", format!("✓ Account '{name}' added successfully!").green());
        println!("\n{}", format!("Public key location: {}", pub_key_path.display()).bold());

        if gh_uploaded {
            println!(
                "{}",
                format!("✓ Key uploaded to GitHub (@{username}) via gh CLI — nothing more to do.").green()
            );
        } else {
            println!("Add this key to GitHub: Settings → SSH and GPG keys → New SSH key");
            println!("To display public key: cat {}", pub_key_path.display());
            if skip_gh {
                println!("{}", "(--no-gh passed, skipped automatic upload)".dimmed());
            } else if !gh_available {
                println!(
                    "{}",
                    "Tip: install GitHub CLI (gh) to auto-upload keys next time: https://cli.github.com".dimmed()
                );
            }
        }
        Ok(true)
    }

    fn update_ssh_config(&self, name: &str) -> Result<bool> {
        let Some(account) = self.accounts.get(name) else {
            println!("{}", format!("Account {name} not found for SSH config update").red());
            return Ok(false);
        };

        let config_entry = format!(
            "\n# GitHub Account: {name}\nHost {}\n    HostName github.com\n    User git\n    IdentityFile ~/.ssh/{}\n",
            account.host_alias, account.key_name
        );

        fs::create_dir_all(&self.ssh_dir).ok();

        let existing_content = fs::read_to_string(&self.ssh_config).unwrap_or_default();

        if !existing_content.contains(&format!("# GitHub Account: {name}")) {
            let mut content = existing_content;
            content.push_str(&config_entry);
            fs::write(&self.ssh_config, content).context("Error updating SSH config")?;
            println!("{}", "✓ SSH config updated".green());
        }
        Ok(true)
    }

    pub fn switch_account(&self, name: &str, repo_path: &Path) -> Result<bool> {
        let Some(account) = self.accounts.get(name) else {
            println!("{}", format!("Error: Account '{name}' not found").red());
            self.list_accounts();
            return Ok(false);
        };

        if !repo_path.join(".git").exists() {
            println!(
                "{}",
                format!("Error: Not a git repository: {}", repo_path.display()).red()
            );
            return Ok(false);
        }

        run_git(repo_path, &["config", "user.email", &account.email])?;
        run_git(repo_path, &["config", "user.name", &account.username])?;

        println!("{}", format!("✓ Switched to account: {name}").green());
        println!("  Email: {}", account.email);
        println!("  Username: {}", account.username);
        Ok(true)
    }

    pub fn list_accounts(&self) {
        if self.accounts.is_empty() {
            println!("{}", "No accounts configured yet".yellow());
            return;
        }

        let mut table = Table::new();
        table.load_preset(UTF8_FULL);
        table.set_header(vec![
            Cell::new("Account Name").fg(TableColor::Cyan),
            Cell::new("GitHub Username").fg(TableColor::Magenta),
            Cell::new("Email").fg(TableColor::Green),
            Cell::new("SSH Host Alias").fg(TableColor::Blue),
            Cell::new("SSH Key").fg(TableColor::Yellow),
        ]);

        for (name, info) in &self.accounts {
            table.add_row(vec![
                name.clone(),
                info.username.clone(),
                info.email.clone(),
                info.host_alias.clone(),
                info.key_name.clone(),
            ]);
        }

        println!("{table}");
    }

    pub fn current_account(&self, repo_path: &Path) -> Result<()> {
        if !repo_path.join(".git").exists() {
            println!(
                "{}",
                format!("Error: Not a git repository: {}", repo_path.display()).red()
            );
            return Ok(());
        }

        let email = git_output(repo_path, &["config", "user.email"]);
        let name = git_output(repo_path, &["config", "user.name"]);

        match (name, email) {
            (Some(name), Some(email)) => {
                println!(
                    "{}",
                    format!(
                        "Current git configuration in {}\n  Name:  {name}\n  Email: {email}",
                        repo_path.display()
                    )
                    .blue()
                );
            }
            _ => println!("{}", "Git user not configured for this repository".yellow()),
        }
        Ok(())
    }

    pub fn clone_with_account(
        &self,
        account: &str,
        repo_url: &str,
        target_dir: Option<String>,
    ) -> Result<bool> {
        let Some(account_info) = self.accounts.get(account) else {
            println!("{}", format!("Error: Account '{account}' not found").red());
            return Ok(false);
        };

        let mut url = repo_url.to_string();
        if url.contains("github.com") {
            if let Some(parts) = url.strip_prefix("https://github.com/") {
                let parts = parts.trim_end_matches(".git");
                url = format!("git@{}:{}.git", account_info.host_alias, parts);
            } else if let Some(parts) = url.strip_prefix("git@github.com:") {
                let parts = parts.trim_end_matches(".git");
                url = format!("git@{}:{}.git", account_info.host_alias, parts);
            }
        }

        println!("{}", format!("Cloning repository with account: {account}").blue().bold());
        println!("Repository URL: {url}\n");

        let mut args = vec!["clone".to_string(), url.clone()];
        if let Some(t) = &target_dir {
            args.push(t.clone());
        }

        let pb = spinner("Cloning repository...");
        let status = Command::new("git").args(&args).status();
        pb.finish_and_clear();

        match status {
            Ok(s) if s.success() => {}
            _ => {
                println!("{}", "Error cloning repository".red());
                return Ok(false);
            }
        }

        let cloned_dir = target_dir.unwrap_or_else(|| {
            url.rsplit('/')
                .next()
                .unwrap_or(&url)
                .trim_end_matches(".git")
                .to_string()
        });
        self.switch_account(account, Path::new(&cloned_dir))?;
        Ok(true)
    }

    pub fn remove_account(&mut self, name: &str) -> Result<bool> {
        let Some(account) = self.accounts.get(name) else {
            println!("{}", format!("Error: Account '{name}' not found").red());
            return Ok(false);
        };

        let key_path = self.ssh_dir.join(&account.key_name);
        let _ = Command::new("ssh-add").args(["-d"]).arg(&key_path).output();

        self.accounts.remove(name);
        self.save_accounts()?;

        println!("{}", format!("✓ Account '{name}' removed").green());
        println!("Note: SSH key file still exists at {}", key_path.display());
        println!(
            "Delete manually if needed: rm {} {}.pub",
            key_path.display(),
            key_path.display()
        );
        Ok(true)
    }

    /// Install GitHub CLI (if missing) and print next steps. Backs the
    /// standalone `gitsw install-gh` command.
    pub fn setup_gh(&self) -> Result<()> {
        if gh_present() {
            println!("{}", "✓ GitHub CLI (gh) is already installed".green());
        } else if install_gh_cli() {
            println!("{}", "✓ GitHub CLI installed".green());
        } else {
            return Ok(());
        }

        if gh_authenticated_host() {
            println!("{}", "✓ gh is already authenticated with github.com".green());
        } else {
            println!(
                "{}",
                "Launching `gh auth login` — follow the prompts (a browser window may open)...".blue()
            );
            if run_gh_auth_login_interactive() {
                println!("{}", "✓ Logged in to GitHub via gh CLI".green());
            } else {
                println!(
                    "{}",
                    "gh auth login did not complete. Run it manually later: gh auth login -h github.com".yellow()
                );
            }
        }
        println!(
            "\n{} will now auto-upload new SSH keys to GitHub on `gitsw add`.",
            "gitsw".blue()
        );
        Ok(())
    }

    /// Permanently delete an account: removes the JSON record, the SSH agent
    /// identity, the private/public key files, and the SSH config block.
    /// Unlike `remove_account`, nothing is left behind.
    pub fn delete_account(&mut self, name: &str, force: bool) -> Result<bool> {
        let Some(account) = self.accounts.get(name).cloned() else {
            println!("{}", format!("Error: Account '{name}' not found").red());
            return Ok(false);
        };

        let key_path = self.ssh_dir.join(&account.key_name);
        let pub_path = PathBuf::from(format!("{}.pub", key_path.display()));

        if !force {
            print!(
                "{}",
                format!(
                    "This will permanently delete account '{name}' and its SSH key files ({}, {}). Continue? [y/N] ",
                    key_path.display(),
                    pub_path.display()
                )
                .yellow()
            );
            io::stdout().flush().ok();
            let mut input = String::new();
            io::stdin().read_line(&mut input).ok();
            if !matches!(input.trim().to_lowercase().as_str(), "y" | "yes") {
                println!("{}", "Aborted.".yellow());
                return Ok(false);
            }
        }

        let _ = Command::new("ssh-add").args(["-d"]).arg(&key_path).output();

        let mut deleted_files = Vec::new();
        for path in [&key_path, &pub_path] {
            if path.exists() {
                match fs::remove_file(path) {
                    Ok(()) => deleted_files.push(path.display().to_string()),
                    Err(e) => println!(
                        "{}",
                        format!("Warning: could not delete {}: {e}", path.display()).yellow()
                    ),
                }
            }
        }

        if self.ssh_config.exists() {
            let content = fs::read_to_string(&self.ssh_config).unwrap_or_default();
            let updated = remove_ssh_config_block(&content, name);
            if updated != content {
                fs::write(&self.ssh_config, updated).context("Error updating SSH config")?;
            }
        }

        self.accounts.remove(name);
        self.save_accounts()?;

        println!("{}", format!("✓ Account '{name}' permanently deleted").green());
        if !deleted_files.is_empty() {
            println!("  Removed SSH key files: {}", deleted_files.join(", "));
        }
        println!("  Removed SSH config entry and account record");
        Ok(true)
    }

    pub fn test_connection(&self, name: &str) -> Result<bool> {
        let Some(account) = self.accounts.get(name) else {
            println!("{}", format!("Error: Account '{name}' not found").red());
            return Ok(false);
        };

        println!("{}", format!("Testing SSH connection for account: {name}").blue().bold());

        let output = Command::new("ssh")
            .args(["-T", &format!("git@{}", account.host_alias)])
            .output();

        match output {
            Ok(o) => {
                let stderr = String::from_utf8_lossy(&o.stderr);
                if stderr.to_lowercase().contains("successfully authenticated") || stderr.contains("Hi") {
                    println!("{}", "✓ Connection successful!".green());
                    println!("{stderr}");
                    Ok(true)
                } else {
                    println!("{}", "Connection failed or not authenticated".red());
                    println!("{stderr}");
                    Ok(false)
                }
            }
            Err(e) => {
                println!("{}", format!("Error: {e}").red());
                Ok(false)
            }
        }
    }

    pub fn fix_remote(&self, name: &str, repo_path: &Path, remote_name: &str) -> Result<bool> {
        let Some(account) = self.accounts.get(name) else {
            println!("{}", format!("Error: Account '{name}' not found").red());
            return Ok(false);
        };

        if !repo_path.join(".git").exists() {
            println!(
                "{}",
                format!("Error: Not a git repository: {}", repo_path.display()).red()
            );
            return Ok(false);
        }

        let remotes_out = git_output(repo_path, &["remote"]);
        let remotes: Vec<String> = remotes_out
            .unwrap_or_default()
            .lines()
            .map(|s| s.to_string())
            .filter(|s| !s.is_empty())
            .collect();

        let mut remote_name = remote_name.to_string();
        if !remotes.contains(&remote_name) {
            if let Some(first) = remotes.first() {
                println!(
                    "{}",
                    format!("'origin' not found, using remote: {first}").yellow()
                );
                remote_name = first.clone();
            } else {
                println!("{}", "Error: No remotes configured in this repository".red());
                println!("{}", "Add one with: git remote add origin <url>".yellow());
                return Ok(false);
            }
        }

        let Some(current_url) = git_output(repo_path, &["remote", "get-url", &remote_name]) else {
            bail!("Could not read remote URL for {remote_name}");
        };
        let current_url = current_url.trim().to_string();

        if current_url.starts_with("git@") {
            println!("{}", format!("Remote is already using SSH: {current_url}").yellow());
            if current_url.contains(&account.host_alias) {
                println!("{}", "✓ Already configured correctly".green());
                if current_url.contains("github.com:") || current_url.contains("github.com-") {
                    let parts = current_url.rsplit_once(':').map(|(_, p)| p).unwrap_or("");
                    let new_url = format!("git@{}:{}", account.host_alias, parts);
                    run_git(repo_path, &["remote", "set-url", &remote_name, &new_url])?;
                    println!(
                        "{}",
                        format!("✓ Updated SSH remote to use account: {name}").green()
                    );
                    println!("  Remote: {remote_name}");
                    println!("  Old: {current_url}");
                    println!("  New: {new_url}");
                    return Ok(true);
                }
            }
            return Ok(true);
        }

        if let Some(parts) = current_url.strip_prefix("https://github.com/") {
            let parts = parts.trim_end_matches(".git");
            let new_url = format!("git@{}:{}.git", account.host_alias, parts);
            run_git(repo_path, &["remote", "set-url", &remote_name, &new_url])?;
            self.switch_account(name, repo_path)?;

            println!("{}", format!("✓ Converted remote to SSH with account: {name}").green());
            println!("  Remote: {remote_name}");
            println!("  Old: {current_url}");
            println!("  New: {new_url}");
            Ok(true)
        } else {
            println!("{}", format!("Unsupported remote URL format: {current_url}").yellow());
            Ok(false)
        }
    }
}

fn command_exists(cmd: &str) -> bool {
    Command::new(cmd)
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn prompt_yes_no(msg: &str) -> bool {
    print!("{}", msg.yellow());
    io::stdout().flush().ok();
    let mut input = String::new();
    io::stdin().read_line(&mut input).ok();
    matches!(input.trim().to_lowercase().as_str(), "y" | "yes")
}

/// Refresh this process's PATH from the registry-backed Machine/User values.
/// Needed because a PATH change made by an installer we just ran (e.g. via
/// winget) is invisible to our own already-running process otherwise.
#[cfg(windows)]
fn refresh_path_from_registry() {
    let output = Command::new("powershell")
        .args([
            "-NoProfile",
            "-Command",
            "[System.Environment]::GetEnvironmentVariable('Path','Machine') + ';' + [System.Environment]::GetEnvironmentVariable('Path','User')",
        ])
        .output();
    if let Ok(o) = output {
        if o.status.success() {
            let path = String::from_utf8_lossy(&o.stdout).trim().to_string();
            if !path.is_empty() {
                std::env::set_var("PATH", path);
            }
        }
    }
}

#[cfg(not(windows))]
fn refresh_path_from_registry() {}

/// Check whether `gh` is runnable, first refreshing this process's PATH from
/// the registry — a prior install (by us or anything else) after this
/// process started is otherwise invisible to `Command::new("gh")`.
fn gh_present() -> bool {
    refresh_path_from_registry();
    command_exists("gh")
}

fn gh_authenticated_host() -> bool {
    Command::new("gh")
        .args(["auth", "status", "-h", "github.com"])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Run `gh auth login` with inherited stdio so the user can complete gh's
/// own interactive prompts (and any browser-based device flow) directly.
fn run_gh_auth_login_interactive() -> bool {
    Command::new("gh")
        .args(["auth", "login", "-h", "github.com"])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

/// Install GitHub CLI via winget (Windows) so keys can be auto-uploaded.
/// On other platforms this just points the user at the install docs.
/// Success is judged by whether `gh` actually runs afterward, not by
/// winget's exit code — winget returns a non-zero "no upgrade available"
/// code when gh is already installed, which is not a real failure.
fn install_gh_cli() -> bool {
    #[cfg(windows)]
    {
        println!("{}", "Installing GitHub CLI via winget...".blue().bold());
        let pb = spinner("Installing GitHub CLI...");
        let result = Command::new("winget")
            .args([
                "install",
                "--id",
                "GitHub.cli",
                "-e",
                "--accept-package-agreements",
                "--accept-source-agreements",
            ])
            .output();
        pb.finish_and_clear();

        if gh_present() {
            return true;
        }
        if let Ok(o) = result {
            let stderr = String::from_utf8_lossy(&o.stderr);
            let stdout = String::from_utf8_lossy(&o.stdout);
            let msg = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
            println!("{}", format!("Failed to install gh via winget: {msg}").red());
        }
        false
    }
    #[cfg(not(windows))]
    {
        println!(
            "{}",
            "Automatic install is only wired up for winget (Windows) right now. Install GitHub CLI from https://cli.github.com and re-run.".yellow()
        );
        false
    }
}

/// Upload a freshly generated public key to GitHub via `gh ssh-key add`,
/// switching `gh`'s active account first if it isn't already the target user.
/// Returns true only on a confirmed successful upload; any failure just
/// falls back to printing the manual instructions.
fn upload_ssh_key_via_gh(pub_key_path: &Path, username: &str, key_name: &str) -> bool {
    let current_login = Command::new("gh")
        .args(["api", "user", "-q", ".login"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string());

    let already_matched = current_login
        .as_deref()
        .is_some_and(|l| l.eq_ignore_ascii_case(username));

    if !already_matched {
        let switched = Command::new("gh")
            .args(["auth", "switch", "--hostname", "github.com", "--user", username])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if !switched {
            println!(
                "{}",
                format!(
                    "gh CLI is installed but not authenticated as '{username}'. Run `gh auth login -h github.com` for that account and re-add, or upload the key manually."
                )
                .yellow()
            );
            return false;
        }
    }

    let pb = spinner("Uploading SSH key to GitHub via gh CLI...");
    let result = Command::new("gh")
        .args(["ssh-key", "add"])
        .arg(pub_key_path)
        .args(["--title", key_name])
        .output();
    pb.finish_and_clear();

    match result {
        Ok(o) if o.status.success() => true,
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            println!(
                "{}",
                format!("Warning: gh could not upload the SSH key: {}", stderr.trim()).yellow()
            );
            false
        }
        Err(e) => {
            println!("{}", format!("Warning: failed to run gh: {e}").yellow());
            false
        }
    }
}

fn run_git(repo_path: &Path, args: &[&str]) -> Result<()> {
    let output = Command::new("git")
        .current_dir(repo_path)
        .args(args)
        .output()
        .context("Failed to run git")?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        bail!("git {} failed: {stderr}", args.join(" "));
    }
    Ok(())
}

/// Strip the `# GitHub Account: {name}` block written by `update_ssh_config`
/// out of an SSH config file's contents.
fn remove_ssh_config_block(content: &str, name: &str) -> String {
    let marker = format!("# GitHub Account: {name}");
    let lines: Vec<&str> = content.lines().collect();
    let mut result: Vec<&str> = Vec::with_capacity(lines.len());
    let mut i = 0;
    while i < lines.len() {
        if lines[i] == marker {
            if result.last().is_some_and(|l| l.is_empty()) {
                result.pop();
            }
            i += 1;
            while i < lines.len() && !lines[i].is_empty() && !lines[i].starts_with("# GitHub Account:") {
                i += 1;
            }
            if i < lines.len() && lines[i].is_empty() {
                i += 1;
            }
            continue;
        }
        result.push(lines[i]);
        i += 1;
    }
    let mut out = result.join("\n");
    if content.ends_with('\n') && !out.is_empty() {
        out.push('\n');
    }
    out
}

fn git_output(repo_path: &Path, args: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .current_dir(repo_path)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

#[cfg(unix)]
fn set_key_permissions(key_path: &Path) {
    use std::os::unix::fs::PermissionsExt;
    let _ = fs::set_permissions(key_path, fs::Permissions::from_mode(0o600));
    let pub_path = key_path.with_extension("pub");
    if pub_path.exists() {
        let _ = fs::set_permissions(&pub_path, fs::Permissions::from_mode(0o644));
    }
}

#[cfg(windows)]
fn set_key_permissions(_key_path: &Path) {
    println!(
        "{}",
        "Warning: File permissions not set on Windows. Ensure SSH keys are secure.".yellow()
    );
}

#[cfg(test)]
mod tests {
    use super::remove_ssh_config_block;

    #[test]
    fn removes_middle_block_keeps_neighbors() {
        let content = "\
Host somewhere-else
    HostName example.com

# GitHub Account: work
Host github.com-work
    HostName github.com
    User git
    IdentityFile ~/.ssh/id_ed25519_work

# GitHub Account: personal
Host github.com-personal
    HostName github.com
    User git
    IdentityFile ~/.ssh/id_ed25519_personal
";
        let out = remove_ssh_config_block(content, "work");
        assert!(!out.contains("# GitHub Account: work"));
        assert!(!out.contains("github.com-work"));
        assert!(out.contains("# GitHub Account: personal"));
        assert!(out.contains("somewhere-else"));
    }

    #[test]
    fn removes_only_block_leaves_empty() {
        let content = "\n# GitHub Account: work\nHost github.com-work\n    HostName github.com\n    User git\n    IdentityFile ~/.ssh/id_ed25519_work\n";
        let out = remove_ssh_config_block(content, "work");
        assert_eq!(out.trim(), "");
    }

    #[test]
    fn leaves_content_unchanged_when_name_not_found() {
        let content = "Host foo\n    HostName foo.com\n";
        let out = remove_ssh_config_block(content, "missing");
        assert_eq!(out, content);
    }
}
