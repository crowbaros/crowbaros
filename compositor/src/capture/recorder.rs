use fulcrum_wire::protocol::{
    crowbar_recorder_v1::crowbar_recorder_source_manager_v1::{self, lock_state},
    wayland::wl_display,
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    geometry::Rect,
    model::{capture::CaptureSourceKind, ids::ClientId},
};

pub(crate) const RECORDER_SOURCE_MANAGER_VERSION: u32 = 1;

impl State {
    pub(crate) fn recorder_source_manager_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        request: crowbar_recorder_source_manager_v1::Request,
    ) -> Result<(), ProtocolError> {
        let crowbar_recorder_source_manager_v1::Request::CreateRegionSource {
            source,
            output,
            x,
            y,
            width,
            height,
        } = request
        else {
            return Ok(());
        };
        if x < 0 || y < 0 || width <= 0 || height <= 0 {
            return Err(ProtocolError {
                object,
                code: crowbar_recorder_source_manager_v1::error::INVALID_REGION,
                message: format!("invalid region ({x}, {y}, {width}x{height})"),
            });
        }
        let Some(ObjectKind::Output(number)) = self
            .client(client_id)
            .and_then(|client| client.objects.get(&output.0))
            .map(|output| &output.kind)
        else {
            return Err(ProtocolError {
                object,
                code: wl_display::error::INVALID_OBJECT,
                message: format!("object {} is not a wl_output", output.0),
            });
        };
        let region = CaptureSourceKind::Region(*number, Rect::new(x, y, width, height));
        self.create_capture_source(client_id, object, source, region)
    }

    pub(crate) fn recorder_source_manager_bound(&mut self, client_id: ClientId, object: u32) {
        let state = self.recorder_lock_state();
        if let Some(client) = self.client_mut(client_id) {
            client.send(object, crowbar_recorder_source_manager_v1::Event::LockState { state });
        }
    }

    /// The session was just locked or unlocked. The recorder is told, and
    /// then a lock stops each of its sessions, failing the frame that waits,
    /// before anything else can be drawn.
    pub(crate) fn recorder_lock_changed(&mut self) {
        let managers: Vec<(ClientId, u32)> = self
            .connected_clients()
            .flat_map(|(&client, held)| {
                held.objects
                    .iter()
                    .filter(|(_, object)| matches!(object.kind, ObjectKind::RecorderSourceManager))
                    .map(move |(&object, _)| (client, object))
            })
            .collect();
        for (client, object) in managers {
            self.recorder_source_manager_bound(client, object);
        }
        if self.locked() {
            self.stop_recorder_sessions();
            self.hold_lock_screen();
        }
    }

    fn recorder_lock_state(&self) -> u32 {
        if self.locked() {
            lock_state::LOCKED
        } else {
            lock_state::UNLOCKED
        }
    }
}
