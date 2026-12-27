use super::{
    identity_check::{KEY_ENTER, KEY_ESC, press, type_text, wait_for_check},
    person_only::assert_program_messages,
};
use crate::common::{Compositor, contract::Contract, control::Control, own_uid};

#[test]
fn fulcrum_takes_and_answers_every_message_of_the_unlock_authoritys_channel() {
    let mut contract = Contract::of("unlock-authority");
    let compositor = Compositor::start();
    let path = compositor.dir.join("authority");
    let socket = path.clone();
    compositor.with(move |state| state.listen_for_unlock_authority(&socket, own_uid()).unwrap());
    let mut authority = Control::at(&path);
    let answer = |authority: &mut Control, request: &str| {
        authority.send(request);
        authority.frame().expect("the authority was sent no reply")
    };

    let reply = answer(&mut authority, &contract.request("lock"));
    contract.assert_reply("lock", &reply);
    assert!(compositor.with(|state| state.locked()), "lock did not lock the desktop");

    let reply = answer(&mut authority, &contract.request("unlock"));
    contract.assert_reply("unlock", &reply);
    assert!(
        !compositor.with(|state| state.locked()),
        "unlock did not unlock the desktop"
    );

    authority.send(&contract.request("check"));
    wait_for_check(&compositor);
    type_text(&compositor, "correct \"horse\"");
    press(&compositor, KEY_ENTER);
    contract.assert_reply("check.password", &authority.frame().expect("no password was sent"));
    authority.send(&contract.request("check-again"));
    wait_for_check(&compositor);
    press(&compositor, KEY_ESC);
    contract.assert_reply("check.cancelled", &authority.frame().expect("no cancel was sent"));
    authority.send(&contract.request("check"));
    wait_for_check(&compositor);
    type_text(&compositor, "horse");
    press(&compositor, KEY_ENTER);
    authority.frame().expect("no password was sent");
    let reply = answer(&mut authority, &contract.request("check-passed"));
    contract.assert_reply("check-passed", &reply);

    let reply = answer(&mut authority, r#"{"op":"snapshot"}"#);
    contract.assert_reply("error", &reply);

    assert_program_messages(&mut contract, &compositor, &mut authority);

    contract.every_file_was_read();
}
