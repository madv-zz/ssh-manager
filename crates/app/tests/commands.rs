//! Commands in the SSH configuration: what a refusal and an odd name do.

use std::collections::HashSet;
use std::fs;
use std::path::PathBuf;

use ssh_manager::cli::Target;
use ssh_manager::resolve::{Environment, Problem, plan, plan_refusing};

struct Home(PathBuf);

impl Home {
    fn new(name: &str, config: &str) -> Self {
        let id = std::process::id();
        let path = std::env::temp_dir().join(format!("app-commands-{id}-{name}"));
        let _ = fs::remove_dir_all(&path);
        fs::create_dir_all(path.join(".ssh")).expect("dir");
        fs::write(path.join(".ssh/config"), config).expect("config");
        Self(path)
    }

    fn environment(&self) -> Environment {
        let mut environment = Environment::of_this_user();
        environment.read_ssh_config = true;
        environment.home = self.0.clone();
        environment
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn target(host: &str) -> Target {
    Target {
        host: host.to_owned(),
        ..Target::default()
    }
}

#[test]
fn a_refused_match_block_is_left_out() {
    let home = Home::new("match", "Match exec \"check-something\"\n  User other\n");
    let environment = home.environment();
    let none = HashSet::new();
    let Err(Problem::Approval(commands)) = plan(&target("router"), &environment, &none) else {
        panic!("not asked");
    };
    let refused = commands.into_iter().collect();
    let plan = plan_refusing(&target("router"), &environment, &none, &refused).expect("goes on");
    assert_ne!(plan.hops[0].user, "other");
}

#[test]
fn a_name_a_shell_would_read_is_not_put_in_a_command() {
    let home = Home::new(
        "name",
        "Host *\n  HostName 192.0.2.1\n  ProxyCommand relay %n\n",
    );
    let result = plan(&target("router;id"), &home.environment(), &HashSet::new());
    assert!(matches!(result, Err(Problem::Invalid(_))), "{result:?}");
    let result = plan(&target("router"), &home.environment(), &HashSet::new());
    assert!(matches!(result, Err(Problem::Approval(_))), "{result:?}");
}
