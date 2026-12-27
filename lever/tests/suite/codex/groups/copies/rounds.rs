use super::*;
use std::time::Instant;

const TEST: &str = r#"import json
import os
import subprocess

def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()

print("whole", git("diff", "--name-only", "lever-base", "lever-start", "--"))
if git("for-each-ref", "refs/lever-previous"):
    print("fix", git("diff", "--name-only", "lever-previous", "lever-start", "--"))
result = subprocess.run(
    ["cargo", "test", "--offline", "--locked", "--lib", "--message-format=json", "positive"],
    env={**os.environ, "CARGO_TARGET_DIR": "target", "CARGO_INCREMENTAL": "0"},
    capture_output=True, text=True
)
for line in result.stdout.splitlines():
    if line.startswith("{"):
        message = json.loads(line)
        if message["reason"] == "compiler-artifact":
            print(message["target"]["name"], "fresh" if message["fresh"] else "compiled")
if result.returncode or "1 passed" not in result.stdout:
    print(result.stderr, result.stdout[-300:])
else:
    print("passed")
"#;

fn fixture(root: &Path) -> String {
    repo(root);
    fs::create_dir(root.join("src")).unwrap();
    fs::create_dir_all(root.join("counts/src")).unwrap();
    fs::write(root.join(".gitignore"), "/target/\n").unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='book'\nversion='0.1.0'\nedition='2024'\n[dependencies]\ncounts={path='counts'}\n",
    )
    .unwrap();
    fs::write(
        root.join("counts/Cargo.toml"),
        "[package]\nname='counts'\nversion='0.1.0'\nedition='2024'\n",
    )
    .unwrap();
    fs::write(root.join("Cargo.lock"), "version = 4\n[[package]]\nname = 'book'\nversion = '0.1.0'\ndependencies = ['counts']\n[[package]]\nname = 'counts'\nversion = '0.1.0'\n").unwrap();
    let counts: String = (0..1500)
        .map(|n| format!("pub fn add_{n}(x: i32) -> i32 {{ x + {n} }}\n"))
        .collect();
    fs::write(root.join("counts/src/lib.rs"), counts).unwrap();
    fs::write(root.join("src/lib.rs"), "").unwrap();
    fs::write(root.join("check.py"), TEST).unwrap();
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "base"]);
    git(root, &["rev-parse", "HEAD"])
}

fn revision(root: &Path, fixed: bool) -> String {
    let value = if fixed { "x.max(0)" } else { "x" };
    let text = format!(
        "pub fn next(x: i32) -> i32 {{ counts::add_1({value}) }}\n#[test] fn positive() {{ assert_eq!(next(1), 2); }}\n"
    );
    fs::write(root.join("src/lib.rs"), text).unwrap();
    if !fixed {
        fs::write(root.join("text"), "next counts from zero").unwrap();
    }
    git(root, &["commit", "-qam", if fixed { "fix" } else { "change" }]);
    git(root, &["rev-parse", "HEAD"])
}

fn measure(again: bool) {
    let dir = TempDir::new();
    let book = dir.0.join("Book");
    let base = fixture(&book);
    let (_lever, mut peer, parent) = at_work(&dir.0, Vec::new(), &book);
    call(&mut peer, json!({"op":"models","instance":"fixture","cwd":book}));
    let mut earlier: Vec<Value> = Vec::new();
    let mut times = Vec::new();
    for key in ["change", "fix"] {
        let reuse = again && key == "fix";
        let id = revision(&book, key == "fix");
        let assignments = (0..3)
            .map(|i| {
                let copy = json!({"type":"copy","start":{"revision":id}});
                let mut task = assignment("fixture", "fixture", "Run here: python3 check.py 2>&1", &copy);
                if reuse {
                    task["continue_child"] = earlier[i]["child"].clone();
                } else {
                    task["workspace"]["compare_with"] = json!(base);
                }
                task
            })
            .collect::<Vec<_>>();
        let calls = json!([in_copies(key, &assignments)]);
        let start = Instant::now();
        let n = send_calls(&dir.0, &mut peer, &parent, calls);
        let receipt = tool_results(&mut peer, &parent, n)["replies"][0].clone();
        let tasks = receipt["tasks"].as_array().unwrap_or_else(|| panic!("{receipt}"));
        let results = report(&mut peer, &parent, n);
        let elapsed = start.elapsed();
        times.push(elapsed.as_micros());
        println!("{key} {id} {elapsed:?}");
        assert_eq!(tasks.len(), 3);
        assert_eq!(results.len(), 3);
        for (i, (task, result)) in tasks.iter().zip(&results).enumerate() {
            let dependency = if reuse {
                "fix src/lib.rs\ncounts fresh"
            } else {
                "counts compiled"
            };
            assert_eq!(
                result["answer"],
                format!("whole src/lib.rs\ntext\n{dependency}\nbook compiled\npassed\n"),
                "{result}"
            );
            if key == "fix" {
                assert_eq!(task["child"] == earlier[i]["child"], reuse);
                assert_eq!(task["copy"]["copy_path"] == earlier[i]["copy"]["copy_path"], reuse);
            }
            let copy = Path::new(task["copy"]["copy_path"].as_str().unwrap());
            assert_eq!(git(copy, &["rev-parse", "HEAD"]), id);
            assert_eq!(git(copy, &["rev-parse", "lever-base"]), base);
        }
        earlier.clone_from(tasks);
    }
    println!("Base {base}, round times in microseconds {times:?}");
}

#[test]
#[ignore = "times two groups of three scripted builds"]
fn two_rounds_in_fresh_copies() {
    measure(false);
}

#[test]
#[ignore = "times two groups of three scripted builds"]
fn two_rounds_in_continued_copies() {
    measure(true);
}
