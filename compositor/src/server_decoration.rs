use std::borrow::Cow;

use fulcrum_wire::protocol::server_decoration::{
    org_kde_kwin_server_decoration as decoration, org_kde_kwin_server_decoration_manager as manager,
};

use crate::{
    State,
    client::{ObjectKind, ProtocolError},
    model::ids::{ClientId, SurfaceId},
};

impl State {
    pub(crate) fn kde_decoration_bound(&mut self, client_id: ClientId, object: u32) {
        self.dispatching_client(client_id).send(
            object,
            manager::Event::DefaultMode {
                mode: manager::mode::SERVER,
            },
        );
    }

    pub(crate) fn create_kde_decoration(
        &mut self,
        client_id: ClientId,
        request: manager::Request,
    ) -> Result<(), ProtocolError> {
        let manager::Request::Create { id, surface } = request;
        let surface = self.checked_surface(client_id, surface);
        let client = self.dispatching_client(client_id);
        client.create(
            id,
            Cow::Borrowed(decoration::NAME),
            Some(&decoration::INFO),
            1,
            ObjectKind::KdeDecoration(surface),
        )?;
        self.kde_server_mode(client_id, id.0, surface);
        Ok(())
    }

    pub(crate) fn kde_server_mode(&mut self, client_id: ClientId, object: u32, surface: SurfaceId) {
        self.kde_decoration_request(
            client_id,
            object,
            surface,
            decoration::Request::RequestMode {
                mode: decoration::mode::SERVER,
            },
        );
    }

    pub(crate) fn kde_decoration_request(
        &mut self,
        client_id: ClientId,
        object: u32,
        surface: SurfaceId,
        request: decoration::Request,
    ) {
        use decoration::mode::{CLIENT, NONE, SERVER};
        let before = self.bar_height(surface);
        let xdg_decoration = self.xdg_surface(surface).is_some_and(|xdg| xdg.decoration.is_some());
        let Some(target) = self.find_surface_mut(surface) else {
            return;
        };
        match request {
            decoration::Request::Release => {
                if target.kde_client_frame == Some(object) {
                    target.kde_client_frame = None;
                }
            }
            decoration::Request::RequestMode { mode } => {
                let mode = if !xdg_decoration && matches!(mode, CLIENT | NONE) {
                    mode
                } else {
                    SERVER
                };
                target.kde_client_frame = (mode != SERVER).then_some(object);
                if let Some(xdg) = self.find_xdg_mut(surface) {
                    xdg.client_frame = false;
                    xdg.drop_frame = false;
                }
                self.dispatching_client(client_id)
                    .send(object, decoration::Event::Mode { mode });
            }
        }
        if self.bar_height(surface) != before {
            self.fit_moved_window(surface);
            self.queue_redraw_for(surface);
        }
    }
}
