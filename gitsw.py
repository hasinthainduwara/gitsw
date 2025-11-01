#!/usr/bin/env python3
"""
GitHub Account Switcher CLI Tool
Manages and switches between multiple GitHub accounts with SSH keys and git config
"""

import os
import sys
import json
import subprocess
import logging
import stat
import re
from pathlib import Path
from typing import Dict, List, Optional
import argparse
from tabulate import tabulate

from rich.console import Console
from rich.prompt import Prompt, Confirm
from rich.progress import Progress, SpinnerColumn, TextColumn
from rich.table import Table
from rich.panel import Panel
from rich.text import Text


class GitHubAccountManager:
    def __init__(self):
        self.ssh_dir = Path.home() / ".ssh"
        self.config_file = Path.home() / ".github_accounts.json"
        self.ssh_config = self.ssh_dir / "config"
        self.accounts = self.load_accounts()
        self.logger = logging.getLogger(__name__)
        logging.basicConfig(level=logging.INFO, format='%(asctime)s - %(levelname)s - %(message)s')
        self.console = Console()

    def validate_email(self, email: str) -> bool:
        """Validate email format"""
        pattern = r'^[a-zA-Z0-9._%+-]+@[a-zA-Z0-9.-]+\.[a-zA-Z]{2,}$'
        return re.match(pattern, email) is not None

    def validate_name(self, name: str) -> bool:
        """Validate account name"""
        return bool(name and name.replace('_', '').replace('-', '').isalnum())

    def load_accounts(self) -> Dict:
        """Load saved accounts from config file"""
        if self.config_file.exists():
            try:
                with open(self.config_file, 'r') as f:
                    return json.load(f)
            except json.JSONDecodeError as e:
                self.logger.error(f"Config file corrupted: {e}")
                self.console.print("[red]Error: Config file corrupted. Starting with empty accounts.[/red]")
                return {}
            except Exception as e:
                self.logger.error(f"Error loading config: {e}")
                self.console.print("[red]Error loading config file.[/red]")
                return {}
        return {}

    def save_accounts(self):
        """Save accounts to config file"""
        try:
            with open(self.config_file, 'w') as f:
                json.dump(self.accounts, f, indent=2)
            self.logger.info("Accounts saved successfully")
        except Exception as e:
            self.logger.error(f"Error saving accounts: {e}")
            self.console.print("[red]Error saving accounts to file.[/red]")

    def add_account(self, name: str, email: str, username: str, key_name: Optional[str] = None):
        """Add a new GitHub account"""
        # Input validation
        if not self.validate_name(name):
            self.console.print("[red]Error: Invalid account name. Use only alphanumeric characters, underscores, and hyphens.[/red]")
            return False
        if not self.validate_email(email):
            self.console.print("[red]Error: Invalid email format.[/red]")
            return False
        if not username:
            self.console.print("[red]Error: Username cannot be empty.[/red]")
            return False

        if name in self.accounts:
            self.console.print(f"[red]Error: Account '{name}' already exists[/red]")
            return False

        key_name = key_name or f"id_ed25519_{name}"
        key_path = self.ssh_dir / key_name

        # Check if SSH key exists
        if not key_path.exists():
            self.console.print(f"\n[bold blue]Generating SSH key: {key_name}[/bold blue]")
            with Progress(SpinnerColumn(), TextColumn("[progress.description]{task.description}"), console=self.console) as progress:
                task = progress.add_task("Generating SSH key...", total=1)
                try:
                    subprocess.run(
                        ["ssh-keygen", "-t", "ed25519", "-C", email, "-f", str(key_path), "-N", ""],
                        check=True,
                        capture_output=True
                    )
                    progress.update(task, completed=1)
                    self.console.print(f"[green]✓ SSH key generated: {key_path}[/green]")
                except subprocess.CalledProcessError as e:
                    self.logger.error(f"Error generating SSH key: {e}")
                    self.console.print(f"[red]Error generating SSH key: {e}[/red]")
                    return False

            # Set file permissions for security
            try:
                os.chmod(key_path, stat.S_IRUSR | stat.S_IWUSR)  # 0o600
                os.chmod(key_path.with_suffix('.pub'), stat.S_IRUSR | stat.S_IWUSR | stat.S_IRGRP | stat.S_IROTH)  # 0o644
                self.logger.info(f"Set secure permissions on SSH keys for {name}")
            except OSError as e:
                self.logger.warning(f"Could not set file permissions: {e}")
                if os.name == 'nt':  # Windows
                    self.console.print("[yellow]Warning: File permissions not set on Windows. Ensure SSH keys are secure.[/yellow]")
                else:
                    self.console.print("[yellow]Warning: Could not set file permissions.[/yellow]")

        # Add to SSH agent
        self.console.print(f"[bold blue]Adding key to SSH agent...[/bold blue]")
        with Progress(SpinnerColumn(), TextColumn("[progress.description]{task.description}"), console=self.console) as progress:
            task = progress.add_task("Adding key to SSH agent...", total=1)
            try:
                subprocess.run(["ssh-add", str(key_path)], check=True, capture_output=True)
                progress.update(task, completed=1)
                self.console.print("[green]✓ Key added to SSH agent[/green]")
            except subprocess.CalledProcessError as e:
                self.logger.warning(f"Could not add key to SSH agent: {e}")
                self.console.print("[yellow]Warning: Could not add key to SSH agent. Try: eval \"$(ssh-agent -s)\"[/yellow]")

        # Save account
        self.accounts[name] = {
            "email": email,
            "username": username,
            "key_name": key_name,
            "host_alias": f"github.com-{name}"
        }
        self.save_accounts()

        # Update SSH config
        self.update_ssh_config(name)

        self.console.print(f"\n[green]✓ Account '{name}' added successfully![/green]")
        self.console.print(f"\n[bold]Public key location: {key_path}.pub[/bold]")
        self.console.print(f"Add this key to GitHub: Settings → SSH and GPG keys → New SSH key")
        self.console.print(f"\nTo display public key: cat {key_path}.pub")
        return True

    def update_ssh_config(self, name: str):
        """Update SSH config file with account"""
        account = self.accounts.get(name)
        if not account:
            self.logger.error(f"Account {name} not found for SSH config update")
            return False

        config_entry = f"""
# GitHub Account: {name}
Host {account['host_alias']}
    HostName github.com
    User git
    IdentityFile ~/.ssh/{account['key_name']}
"""

        try:
            if not self.ssh_dir.exists():
                self.ssh_dir.mkdir(parents=True, exist_ok=True)

            # Read existing config
            existing_content = ""
            if self.ssh_config.exists():
                with open(self.ssh_config, 'r') as f:
                    existing_content = f.read()

            # Check if account already in config
            if f"# GitHub Account: {name}" not in existing_content:
                with open(self.ssh_config, 'a') as f:
                    f.write(config_entry)
                self.logger.info(f"SSH config updated for account {name}")
                self.console.print("[green]✓ SSH config updated[/green]")
                return True
            else:
                self.logger.info(f"SSH config already contains account {name}")
                return True
        except Exception as e:
            self.logger.error(f"Error updating SSH config: {e}")
            self.console.print("[red]Error updating SSH config.[/red]")
            return False

    def switch_account(self, name: str, repo_path: str = "."):
        """Switch to a different account in the current repository"""
        account = self.accounts.get(name)
        if not account:
            self.console.print(f"[red]Error: Account '{name}' not found[/red]")
            self.list_accounts()
            return False

        repo_path = Path(repo_path)
        if not (repo_path / ".git").exists():
            self.console.print(f"[red]Error: Not a git repository: {repo_path}[/red]")
            return False

        try:
            # Change to repo directory
            os.chdir(repo_path)

            # Set git config
            subprocess.run(
                ["git", "config", "user.email", account["email"]],
                check=True,
                capture_output=True
            )
            subprocess.run(
                ["git", "config", "user.name", account["username"]],
                check=True,
                capture_output=True
            )

            self.logger.info(f"Switched to account {name} in {repo_path}")
            self.console.print(f"[green]✓ Switched to account: {name}[/green]")
            self.console.print(f"  Email: {account['email']}")
            self.console.print(f"  Username: {account['username']}")
            return True
        except subprocess.CalledProcessError as e:
            self.logger.error(f"Error switching account: {e}")
            self.console.print(f"[red]Error switching account: {e}[/red]")
            return False
        except OSError as e:
            self.logger.error(f"Error changing directory: {e}")
            self.console.print(f"[red]Error accessing repository path: {e}[/red]")
            return False

    def list_accounts(self):
        """List all configured accounts"""
        if not self.accounts:
            self.console.print("[yellow]No accounts configured yet[/yellow]")
            return

        table = Table(title="GitHub Accounts")
        table.add_column("Account Name", style="cyan", no_wrap=True)
        table.add_column("GitHub Username", style="magenta")
        table.add_column("Email", style="green")
        table.add_column("SSH Host Alias", style="blue")
        table.add_column("SSH Key", style="yellow")

        for name, info in self.accounts.items():
            table.add_row(
                name,
                info["username"],
                info["email"],
                info["host_alias"],
                info["key_name"]
            )

        self.console.print(table)

    def current_account(self, repo_path: str = "."):
        """Show current account configured for repository"""
        repo_path = Path(repo_path)
        if not (repo_path / ".git").exists():
            self.console.print(f"[red]Error: Not a git repository: {repo_path}[/red]")
            return

        try:
            os.chdir(repo_path)
            result = subprocess.run(
                ["git", "config", "user.email"],
                check=True,
                capture_output=True,
                text=True
            )
            email = result.stdout.strip()

            result = subprocess.run(
                ["git", "config", "user.name"],
                check=True,
                capture_output=True,
                text=True
            )
            name = result.stdout.strip()

            panel = Panel.fit(
                f"[bold]Name:[/bold] {name}\n[bold]Email:[/bold] {email}",
                title=f"Current git configuration in {repo_path}",
                border_style="blue"
            )
            self.console.print(panel)
        except subprocess.CalledProcessError:
            self.console.print("[yellow]Git user not configured for this repository[/yellow]")

    def clone_with_account(self, account: str, repo_url: str, target_dir: Optional[str] = None):
        """Clone a repository with a specific account"""
        account_info = self.accounts.get(account)
        if not account_info:
            self.console.print(f"[red]Error: Account '{account}' not found[/red]")
            return False

        # Convert URL to use custom host alias
        if "github.com" in repo_url:
            # Convert https://github.com/user/repo.git to git@github.com-account:user/repo.git
            if repo_url.startswith("https://"):
                parts = repo_url.replace("https://github.com/", "").replace(".git", "")
                repo_url = f"git@{account_info['host_alias']}:{parts}.git"
            elif "git@github.com:" in repo_url:
                parts = repo_url.replace("git@github.com:", "").replace(".git", "")
                repo_url = f"git@{account_info['host_alias']}:{parts}.git"

        self.console.print(f"[bold blue]Cloning repository with account: {account}[/bold blue]")
        self.console.print(f"Repository URL: {repo_url}\n")

        try:
            clone_args = ["git", "clone", repo_url]
            if target_dir:
                clone_args.append(target_dir)

            with Progress(SpinnerColumn(), TextColumn("[progress.description]{task.description}"), console=self.console) as progress:
                task = progress.add_task("Cloning repository...", total=1)
                subprocess.run(clone_args, check=True)
                progress.update(task, completed=1)

            # Set local git config
            cloned_dir = target_dir or repo_url.split("/")[-1].replace(".git", "")
            self.switch_account(account, cloned_dir)
            self.logger.info(f"Cloned repository {repo_url} with account {account}")
            return True
        except subprocess.CalledProcessError as e:
            self.logger.error(f"Error cloning repository: {e}")
            self.console.print(f"[red]Error cloning repository: {e}[/red]")
            return False

    def remove_account(self, name: str):
        """Remove an account"""
        if name not in self.accounts:
            self.console.print(f"[red]Error: Account '{name}' not found[/red]")
            return False

        key_name = self.accounts[name]["key_name"]
        key_path = self.ssh_dir / key_name

        # Remove from SSH agent
        try:
            subprocess.run(["ssh-add", "-d", str(key_path)], capture_output=True)
        except:
            pass

        del self.accounts[name]
        self.save_accounts()

        self.logger.info(f"Account {name} removed")
        self.console.print(f"[green]✓ Account '{name}' removed[/green]")
        self.console.print(f"Note: SSH key file still exists at {key_path}")
        self.console.print(f"Delete manually if needed: rm {key_path} {key_path}.pub")
        return True

    def test_connection(self, name: str):
        """Test SSH connection for an account"""
        account = self.accounts.get(name)
        if not account:
            self.console.print(f"[red]Error: Account '{name}' not found[/red]")
            return False

        self.console.print(f"[bold blue]Testing SSH connection for account: {name}[/bold blue]")
        try:
            result = subprocess.run(
                ["ssh", "-T", f"git@{account['host_alias']}"],
                capture_output=True,
                text=True,
                timeout=10
            )
            if "successfully authenticated" in result.stderr.lower() or "Hi" in result.stderr:
                self.console.print("[green]✓ Connection successful![/green]")
                self.console.print(result.stderr)
                self.logger.info(f"SSH connection test successful for {name}")
                return True
            else:
                self.console.print("[red]Connection failed or not authenticated[/red]")
                self.console.print(result.stderr)
                self.logger.warning(f"SSH connection test failed for {name}")
                return False
        except subprocess.TimeoutExpired:
            self.console.print("[red]Connection timeout[/red]")
            self.logger.error(f"SSH connection timeout for {name}")
            return False
        except Exception as e:
            self.console.print(f"[red]Error: {e}[/red]")
            self.logger.error(f"Error testing SSH connection for {name}: {e}")
            return False

    def fix_remote(self, name: str, repo_path: str = ".", remote_name: str = "origin"):
        """Convert repository remote from HTTPS to SSH for the specified account"""
        account = self.accounts.get(name)
        if not account:
            self.console.print(f"[red]Error: Account '{name}' not found[/red]")
            return False

        repo_path = Path(repo_path)
        if not (repo_path / ".git").exists():
            self.console.print(f"[red]Error: Not a git repository: {repo_path}[/red]")
            return False

        try:
            os.chdir(repo_path)

            # Check if remote exists
            check_result = subprocess.run(
                ["git", "remote"],
                capture_output=True,
                text=True,
                check=True
            )
            remotes = check_result.stdout.strip().split('\n')
            
            # Auto-select remote if not origin
            if remote_name not in remotes:
                if remotes and remotes[0]:
                    # Use the first available remote
                    remote_name = remotes[0]
                    self.console.print(f"[yellow]'origin' not found, using remote: {remote_name}[/yellow]")
                else:
                    self.console.print("[red]Error: No remotes configured in this repository[/red]")
                    self.console.print("[yellow]Add one with: git remote add origin <url>[/yellow]")
                    return False

            # Get current remote URL
            result = subprocess.run(
                ["git", "remote", "get-url", remote_name],
                capture_output=True,
                text=True,
                check=True
            )
            current_url = result.stdout.strip()

            # Check if already SSH
            if current_url.startswith("git@"):
                self.console.print(f"[yellow]Remote is already using SSH: {current_url}[/yellow]")
                
                # Check if it's using the correct host alias
                if account['host_alias'] in current_url:
                    self.console.print("[green]✓ Already configured correctly[/green]")
                    if "github.com:" in current_url or "github.com-" in current_url:
                        parts = current_url.split(":")[-1]
                        new_url = f"git@{account['host_alias']}:{parts}"
                        subprocess.run(
                            ["git", "remote", "set-url", remote_name, new_url],
                            check=True,
                            capture_output=True
                        )
                        self.console.print(f"[green]✓ Updated SSH remote to use account: {name}[/green]")
                        self.console.print(f"  Remote: {remote_name}")
                        self.console.print(f"  Old: {current_url}")
                        self.console.print(f"  New: {new_url}")
                        return True
            
            # Convert HTTPS to SSH
            if current_url.startswith("https://github.com/"):
                parts = current_url.replace("https://github.com/", "").replace(".git", "")
                new_url = f"git@{account['host_alias']}:{parts}.git"
                
                subprocess.run(
                    ["git", "remote", "set-url", remote_name, new_url],
                    check=True,
                    capture_output=True
                )
                
                # Also update git config for this repo
                self.switch_account(name, repo_path)
                
                self.console.print(f"[green]✓ Converted remote to SSH with account: {name}[/green]")
                self.console.print(f"  Remote: {remote_name}")
                self.console.print(f"  Old: {current_url}")
                self.console.print(f"  New: {new_url}")
                self.logger.info(f"Converted remote to SSH for account {name}")
                return True
            else:
                self.console.print(f"[yellow]Unsupported remote URL format: {current_url}[/yellow]")
                return False

        except subprocess.CalledProcessError as e:
            self.logger.error(f"Error fixing remote: {e}")
            stderr_msg = e.stderr.decode() if isinstance(e.stderr, bytes) else (e.stderr if e.stderr else str(e))
            self.console.print(f"[red]Error: {stderr_msg}[/red]")
            return False
        except Exception as e:
            self.logger.error(f"Error fixing remote: {e}")
            self.console.print(f"[red]Error: {e}[/red]")
            return False


def main():
    parser = argparse.ArgumentParser(
        description="GitHub Account Switcher - Manage multiple GitHub accounts",
        formatter_class=argparse.RawDescriptionHelpFormatter
    )

    subparsers = parser.add_subparsers(dest="command", help="Commands")

    # Add account
    add_parser = subparsers.add_parser("add", help="Add a new GitHub account")
    add_parser.add_argument("name", help="Account name (e.g., 'work', 'personal')")
    add_parser.add_argument("email", help="GitHub email")
    add_parser.add_argument("username", help="GitHub username")
    add_parser.add_argument("--key-name", help="Custom SSH key name", default=None)

    # List accounts
    subparsers.add_parser("list", help="List all configured accounts")

    # Switch account
    switch_parser = subparsers.add_parser("switch", help="Switch to a different account")
    switch_parser.add_argument("name", help="Account name to switch to")
    switch_parser.add_argument("--path", default=".", help="Repository path")

    # Clone with account
    clone_parser = subparsers.add_parser("clone", help="Clone a repository with specific account")
    clone_parser.add_argument("account", help="Account name")
    clone_parser.add_argument("repo_url", help="Repository URL")
    clone_parser.add_argument("--target", help="Target directory", default=None)

    # Current account
    current_parser = subparsers.add_parser("current", help="Show current account in repository")
    current_parser.add_argument("--path", default=".", help="Repository path")

    # Test connection
    test_parser = subparsers.add_parser("test", help="Test SSH connection")
    test_parser.add_argument("name", help="Account name")

    # Remove account
    remove_parser = subparsers.add_parser("remove", help="Remove an account")
    remove_parser.add_argument("name", help="Account name to remove")

    # Fix remote
    fix_parser = subparsers.add_parser("fix-remote", help="Convert HTTPS remote to SSH for an account")
    fix_parser.add_argument("name", help="Account name to use")
    fix_parser.add_argument("--path", default=".", help="Repository path")
    fix_parser.add_argument("--remote", default="origin", help="Remote name (default: origin)")

    args = parser.parse_args()

    manager = GitHubAccountManager()

    if args.command == "add":
        manager.add_account(args.name, args.email, args.username, args.key_name)
    elif args.command == "list":
        manager.list_accounts()
    elif args.command == "switch":
        manager.switch_account(args.name, args.path)
    elif args.command == "clone":
        manager.clone_with_account(args.account, args.repo_url, args.target)
    elif args.command == "current":
        manager.current_account(args.path)
    elif args.command == "test":
        manager.test_connection(args.name)
    elif args.command == "remove":
        manager.remove_account(args.name)
    elif args.command == "fix-remote":
        manager.fix_remote(args.name, args.path, args.remote)
    else:
        # Print colored help
        console = Console()
        help_text = """
[bold cyan]GitHub Account Switcher[/bold cyan] - Manage multiple GitHub accounts

[bold yellow]Commands:[/bold yellow]
  add        Add a new GitHub account
  list       List all configured accounts
  switch     Switch to a different account
  clone      Clone a repository with specific account
  current    Show current account in repository
  test       Test SSH connection
  fix-remote Convert HTTPS remote to SSH
  remove     Remove an account

[bold green]Examples:[/bold green]
  [dim]# Add a new account[/dim]
  [blue]gitsw add work work-email@company.com work-username[/blue]

  [dim]# List all accounts[/dim]
  [blue]gitsw list[/blue]

  [dim]# Switch to an account in current repo[/dim]
  [blue]gitsw switch work[/blue]

  [dim]# Clone a repo with specific account[/dim]
  [blue]gitsw clone work https://github.com/company/repo.git[/blue]

  [dim]# Fix HTTPS remote (convert to SSH)[/dim]
  [blue]gitsw fix-remote work[/blue]

  [dim]# Check current account[/dim]
  [blue]gitsw current[/blue]

  [dim]# Test SSH connection[/dim]
  [blue]gitsw test work[/blue]

  [dim]# Remove an account[/dim]
  [blue]gitsw remove work[/blue]
        """
        console.print(help_text)


if __name__ == "__main__":
    main()