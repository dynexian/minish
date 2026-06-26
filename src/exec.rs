// Process layer: builtins run in-process, external commands are spawned here.
use crate::parser::Pipeline;
use std::env;
use std::fs::File;
use std::process::{Command, Stdio, Child};

fn reap_children(children: &mut Vec<Child>) {
    for mut child in children.drain(..) {
        let _ = child.wait();
    }
}

// Returns the exit status code of the pipeline
pub fn execute(pipeline: Pipeline) -> i32 {
    if pipeline.commands.is_empty() {
        return 0;
    }

    // 1. Intercept Built-ins
    // Built-ins only make sense if they are the ONLY command. (e.g. `cd /tmp | ls` is invalid in our simple shell)
    if pipeline.commands.len() == 1 {
        let cmd = &pipeline.commands[0];

        if cmd.argv.is_empty() {
            return 0;
        }

        let prog = &cmd.argv[0];

        match prog.as_str() {
            "exit" => std::process::exit(0),
            "pwd" => {
                match env::current_dir() {
                    Ok(dir) => println!("{}", dir.display()),
                    Err(e) => eprintln!("minish: pwd error: {}", e),
                }
                return 0;
            }
            "cd" => {
                // If no argument, go to $HOME. Otherwise, go to argv.
                let target = if cmd.argv.len() > 1 {
                    cmd.argv[1].clone()
                } else {
                    match env::var("HOME").or_else(|_| env::var("USERPROFILE")) {
                        Ok(home) => home,
                        Err(_) => {
                            eprintln!("minish: cd: HOME not set");
                            return 1;
                        }
                    }
                };

                if let Err(e) = env::set_current_dir(&target) {
                    eprintln!("minish: cd: {}: {}", target, e);
                    return 1;
                }
                return 0;
            }
            _ => {} // Not a built-in, fall through to external commands
        }
    }

    // 2. The External Command Engine
    let mut children: Vec<Child> = Vec::new();
    
    // We need to keep track of the read-end of the previous pipe 
    // so we can plug it into the stdin of the current command.
    let mut prev_pipe_in: Option<Stdio> = None;
    let cmd_count = pipeline.commands.len();

    for (i, cmd) in pipeline.commands.into_iter().enumerate() {
        if cmd.argv.is_empty() {
            return 0;
        }

        let prog = &cmd.argv[0];
        let mut os_cmd = Command::new(prog);
        
        // Pass the arguments (skip the first one, which is the program name)
        os_cmd.args(&cmd.argv[1..]);

        // --- STDIN WIRING ---
        if let Some(ref infile) = cmd.stdin_from {
            // File redirection < beats the pipe
            match File::open(infile) {
                Ok(file) => { os_cmd.stdin(Stdio::from(file)); }
                Err(e) => {
                    eprintln!("minish: {}: {}", infile, e);
                    reap_children(&mut children);
                    return 1; // Abort the whole pipeline if file is bad
                }
            }
        } else if let Some(pipe_in) = prev_pipe_in.take() {
            // Plug in the output from the previous command in the pipe
            os_cmd.stdin(pipe_in);
        } else {
            // First command, just use the terminal's normal keyboard input
            os_cmd.stdin(Stdio::inherit());
        }

        // --- STDOUT WIRING ---
        let is_last = i == cmd_count - 1;
        
        if let Some(ref outfile) = cmd.stdout_to {
            // File redirection >
            match File::create(outfile) {
                Ok(file) => { os_cmd.stdout(Stdio::from(file)); }
                Err(e) => {
                    eprintln!("minish: {}: {}", outfile, e);
                    reap_children(&mut children);
                    return 1;
                }
            }
        } else if !is_last {
            // If it's NOT the last command, we must pipe its output to RAM
            os_cmd.stdout(Stdio::piped());
        } else {
            // Last command, let it print to the terminal screen
            os_cmd.stdout(Stdio::inherit());
        }

        // --- SPAWN THE PROCESS ---
        match os_cmd.spawn() {
            Ok(mut child) => {
                // If we asked for a piped stdout, grab it now so the NEXT command can use it
                if !is_last && cmd.stdout_to.is_none() {
                    if let Some(stdout) = child.stdout.take() {
                        prev_pipe_in = Some(Stdio::from(stdout));
                    }
                }
                children.push(child);
            }
            Err(_) => {
                // Status 127 is the standard Unix code for "Command not found"
                eprintln!("minish: command not found: {}", prog);
                reap_children(&mut children);
                return 127; 
            }
        }
    }

    // 3. The Wait Loop (Zombie Prevention)
    // We must wait for ALL spawned children to finish so they don't become zombies.
    let mut final_status = 0;
    for mut child in children {
        match child.wait() {
            Ok(status) => {
                if let Some(code) = status.code() {
                    final_status = code;
                }
            }
            Err(e) => eprintln!("minish: wait failed: {}", e),
        }
    }

    // The status of the whole pipeline is just the status of the last command
    final_status
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parser::Cmd;
    use crate::TEST_GUARD;
    use std::env;

    #[test]
    fn test_execute_empty_pipeline_returns_zero() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline { commands: vec![] };
        assert_eq!(execute(pipeline), 0);
    }

    #[test]
    fn test_execute_cd_changes_current_dir() {
        let _guard = TEST_GUARD.lock().unwrap();
        let original_dir = env::current_dir().unwrap();
        let target_dir = env::temp_dir();

        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cd".to_string(), target_dir.display().to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 0);
        assert_eq!(env::current_dir().unwrap(), target_dir);

        env::set_current_dir(original_dir).unwrap();
    }

    #[test]
    fn test_execute_pwd_is_builtin_success() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["pwd".to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 0);
    }

    #[test]
    fn test_execute_unknown_command_returns_127() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["nosuchcmd".to_string()],
                stdin_from: None,
                stdout_to: None,
            }],
        };

        assert_eq!(execute(pipeline), 127);
    }

    #[test]
    fn test_execute_redirection_writes_and_reads_file() {
        let _guard = TEST_GUARD.lock().unwrap();
        let original_dir = env::current_dir().unwrap();
        let temp_dir = env::temp_dir().join(format!("minish-redir-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&temp_dir);
        std::fs::create_dir_all(&temp_dir).unwrap();
        env::set_current_dir(&temp_dir).unwrap();

        let output_file = "redir-out.txt";
        let write_pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["echo".to_string(), "data".to_string()],
                stdin_from: None,
                stdout_to: Some(output_file.to_string()),
            }],
        };

        assert_eq!(execute(write_pipeline), 0);
        assert_eq!(std::fs::read_to_string(output_file).unwrap(), "data\n");

        let read_pipeline = Pipeline {
            commands: vec![Cmd {
                argv: vec!["cat".to_string()],
                stdin_from: Some(output_file.to_string()),
                stdout_to: None,
            }],
        };

        assert_eq!(execute(read_pipeline), 0);

        env::set_current_dir(original_dir).unwrap();
        let _ = std::fs::remove_dir_all(&temp_dir);
    }

    #[test]
    fn test_execute_pipeline_runs_concurrently() {
        let _guard = TEST_GUARD.lock().unwrap();
        let pipeline = Pipeline {
            commands: vec![
                Cmd {
                    argv: vec!["yes".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
                Cmd {
                    argv: vec!["head".to_string(), "-3".to_string()],
                    stdin_from: None,
                    stdout_to: None,
                },
            ],
        };

        assert_eq!(execute(pipeline), 0);
    }
}