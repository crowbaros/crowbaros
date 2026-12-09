use crate::common::{contract::Contract, json::Json};

const THREAD_CGROUPS: &str = "/crowbar-lever/threads";

#[test]
fn each_control_group_file_names_the_thread_the_contract_gives_it() {
    let mut contract = Contract::of("thread-cgroup");
    let Json::Object(threads) = Json::read(&contract.file("threads.json")) else {
        panic!("threads.json is no object");
    };
    assert!(!threads.is_empty());

    for (file, thread) in threads {
        let expected = match thread {
            Json::Null => None,
            Json::String(thread) => Some(thread),
            other => panic!("{file} names {other:?}, which is no thread"),
        };
        assert_eq!(
            crowbar_compositor::thread_of_cgroup(&contract.file(&file), THREAD_CGROUPS),
            expected,
            "{file}"
        );
    }

    contract.every_file_was_read();
}
