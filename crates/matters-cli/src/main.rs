//! `matters`: Matters from outside the app (#197), through its automation
//! interface on the session bus. `matters mcp` is the MCP server (#205).

use std::process::ExitCode;

const USAGE: &str = "\
Usage: matters mcp

  mcp    Serve Matters to an MCP client, such as Claude Desktop or Claude
         Code, over standard input and output. The client starts it. The
         client's token goes in MATTERS_TOKEN; see docs/MCP.md.
";

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args
        .iter()
        .map(String::as_str)
        .collect::<Vec<_>>()
        .as_slice()
    {
        ["mcp"] => matters_cli::mcp::run(),
        ["--help" | "-h" | "help"] => {
            print!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => {
            eprint!("{USAGE}");
            ExitCode::from(2)
        }
    }
}
