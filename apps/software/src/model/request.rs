// SPDX-License-Identifier: MIT

use super::act::Act;
use super::item::ItemId;
use super::shelf::Shelf;
use crowbar_actions::job::JobRequest;

/// The job an act asks for, or `None` for an act that begins none.
pub fn of(act: &Act, shelf: &Shelf) -> Option<JobRequest> {
    match act {
        Act::Install {
            id: ItemId::App(name),
            release,
        } => {
            let item = shelf.item(&ItemId::App(name.clone()))?;
            let can_be_held_to_its_page = release.is_some() || !item.is_for_the_person_to_check();
            can_be_held_to_its_page.then_some(JobRequest::Install {
                name: name.clone(),
                revision: item.revision?,
                release: release.clone(),
            })
        }
        Act::Install {
            id: ItemId::Package(name),
            ..
        } => Some(JobRequest::InstallPackages {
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
