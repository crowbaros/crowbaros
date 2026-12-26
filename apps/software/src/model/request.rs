// SPDX-License-Identifier: MIT

use super::act::Act;
use super::item::ItemId;
use super::shelf::Shelf;
use crowbar_actions::job::JobRequest;

/// The job an act asks for, or `None` for an act that begins none.
pub fn of(act: &Act, shelf: &Shelf) -> Option<JobRequest> {
    match act {
        Act::Install(ItemId::App(name)) => Some(JobRequest::Install {
            name: name.clone(),
            revision: shelf.item(&ItemId::App(name.clone()))?.revision?,
        }),
        Act::Install(ItemId::Package(name)) => Some(JobRequest::InstallPackages {
            packages: vec![name.clone()],
        }),
        Act::Update(ItemId::App(name)) => Some(JobRequest::Update { name: name.clone() }),
        Act::Remove {
            id: ItemId::App(name),
            trash,
        } => Some(JobRequest::Remove {
            name: name.clone(),
            trash: *trash,
        }),
        Act::Remove {
            id: ItemId::Package(name),
            ..
        } => Some(JobRequest::RemovePackages {
            packages: vec![name.clone()],
        }),
        Act::AddWebsite { address, name, icon } => Some(JobRequest::AddWebsite {
            address: address.clone(),
            name: name.clone(),
            icon: icon.clone(),
        }),
        _ => None,
    }
}
