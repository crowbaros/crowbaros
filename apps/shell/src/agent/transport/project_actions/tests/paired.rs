use super::*;
use crate::agent::types::PairedGoalAnswer;
use crowbar_protocol::lever::{
    DelegateStatus, FleetLimits, FleetReply, FleetReport, FleetTaskReceipt, FleetTaskReport, FleetTaskState,
    LinkedGoalTask, LinkedProjectRequest,
};
use serde_json::json;

#[test]
fn an_unconfirmed_receipt_is_not_a_confirmed_contact() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("lever");
    let listener = UnixListener::bind(&path).unwrap();
    let projects = ProjectActions::new(&path);
    let address = "127.0.0.1:4567".parse().unwrap();
    let operation = LinkedGoalTask::Status {
        thread: "parent".into(),
        task: "member".into(),
        address,
    };
    let expected = operation.clone();
    let waiting = std::thread::spawn(move || {
        projects.paired_goal(
            LinkedProjectRequest::GoalTask {
                operation: Box::new(operation),
            },
            None,
        )
    });
    let mut peer = connect(&listener);
    let ClientRequest::LinkedProject(sent) = request(&mut peer) else {
        panic!()
    };
    assert_eq!(
        *sent,
        LinkedProjectRequest::GoalTask {
            operation: Box::new(expected)
        }
    );
    let receipt = FleetTaskReceipt {
        id: serde_json::from_value(json!({
            "origin":"Desk","destination":"Writer","pairing":"pair","parent":"parent","turn":1,
            "group":"group","task":"member","position":0,"thread":"offered",
            "goal":{"project":"one","goal":"goal","revision":1,"place":{
                "owner":"Writer","project":"two","folder":"/work/Book","identity":"primary"}}
        }))
        .unwrap(),
        state: FleetTaskState::Unconfirmed,
        child: None,
        check: None,
        independent: false,
        limits: FleetLimits {
            status: DelegateStatus::Unverified,
            capacity: None,
        },
        result: None,
        notice: None,
        decision: None,
        answered: None,
    };
    let reply = Reply::Fleet(Box::new(FleetReply::Received {
        destination: serde_json::from_value(json!({"address":address,"pair":{
            "local":{"id":"Desk","name":"Desk"},"peer":{"id":"Writer","name":"Writer"},"pairing":"pair"
        }}))
        .unwrap(),
        response: FleetReport::Task(Box::new(FleetTaskReport::Receipt(Box::new(receipt)))),
    }));
    peer.write_all(&encode_frame(&reply)).unwrap();
    let PairedGoalAnswer::Saved { contact, task } = waiting.join().unwrap().unwrap() else {
        panic!()
    };
    assert_eq!(task, "member");
    assert!(contact.unwrap_err().contains("unconfirmed"));
}
