// SPDX-License-Identifier: MIT
//! The Bluetooth port on the system bus.

use super::port::{BluezPort, DeviceCall, Fault, Radio};
use super::{CONNECT_LIMIT, PAIR_LIMIT};
use crate::bluez;
use crate::dbus_props::fetch_managed_objects;
use serde::Serialize;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError};
use std::thread;
use std::time::Duration;
use zbus::blocking::Connection;
use zbus::blocking::connection::Builder;
use zbus::zvariant::{DynamicType, ObjectPath, Value};

const AGENT_PATH: &str = "/com/crowbaros/BluezAgent";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";
const QUICK_LIMIT: Duration = Duration::from_secs(5);
const SLOW_LIMIT: Duration = PAIR_LIMIT.saturating_add(CONNECT_LIMIT);

type Connect = Box<dyn Fn(Duration, Option<Agent>) -> zbus::Result<Connection> + Send>;

/// BlueZ on the system bus, which is reached at the first call. Calls that
/// answer at once share one connection, which also holds a scan. Pairing and
/// connecting have another, so a slow answer never holds up a reading.
pub struct Bus {
    connect: Connect,
    quick: Option<Connection>,
    slow: Option<Connection>,
    answer: Option<Receiver<Result<(), Fault>>>,
    agent_limit: Duration,
}

fn open(builder: Builder<'_>, limit: Duration, agent: Option<Agent>) -> zbus::Result<Connection> {
    let builder = builder.method_timeout(limit);
    match agent {
        Some(agent) => builder.serve_at(AGENT_PATH, agent)?.build(),
        None => builder.build(),
    }
}

fn call(
    connection: &Connection,
    path: &str,
    interface: &str,
    method: &str,
    body: &(impl Serialize + DynamicType),
) -> Result<(), Fault> {
    connection.call_method(Some(bluez::BUS_NAME), path, Some(interface), method, body)?;
    Ok(())
}

/// Makes the call on another thread, so whoever asked can stop waiting for it.
fn call_apart(
    connection: Connection,
    path: String,
    interface: &'static str,
    method: &'static str,
    body: impl Serialize + DynamicType + Send + 'static,
) -> Result<Receiver<Result<(), Fault>>, Fault> {
    let (answered, answer) = mpsc::channel();
    thread::Builder::new()
        .name("crowbar-bluetooth-call".into())
        .spawn(move || {
            let _ = answered.send(call(&connection, &path, interface, method, &body));
        })
        .map_err(|_| Fault::Other)?;
    Ok(answer)
}

fn wait_for(answer: &Receiver<Result<(), Fault>>, wait: Duration) -> Option<Result<(), Fault>> {
    match answer.recv_timeout(wait) {
        Ok(answer) => Some(answer),
        Err(RecvTimeoutError::Timeout) => None,
        Err(RecvTimeoutError::Disconnected) => Some(Err(Fault::Other)),
    }
}

fn object(path: &str) -> Result<ObjectPath<'_>, Fault> {
    ObjectPath::try_from(path).map_err(|_| Fault::Gone)
}

impl Bus {
    pub(super) fn new() -> Self {
        Self::over(Box::new(|limit, agent| open(Builder::system()?, limit, agent)))
    }

    fn over(connect: Connect) -> Self {
        Self {
            connect,
            quick: None,
            slow: None,
            answer: None,
            agent_limit: QUICK_LIMIT,
        }
    }

    fn quick(&mut self) -> Result<Connection, Fault> {
        opened(&mut self.quick, &self.connect, QUICK_LIMIT)
    }

    fn slow(&mut self) -> Result<Connection, Fault> {
        opened(&mut self.slow, &self.connect, SLOW_LIMIT)
    }

    fn set(&mut self, path: &str, interface: &str, property: &str, value: bool) -> Result<(), Fault> {
        let body = (interface, property, Value::from(value));
        call(&self.quick()?, path, PROPERTIES, "Set", &body)
    }
}

fn opened(kept: &mut Option<Connection>, connect: &Connect, limit: Duration) -> Result<Connection, Fault> {
    if let Some(connection) = kept {
        return Ok(connection.clone());
    }
    Ok(kept.insert(connect(limit, None)?).clone())
}

impl BluezPort for Bus {
    fn read(&mut self) -> Result<Radio, Fault> {
        Ok(Radio::read(&fetch_managed_objects(&self.quick()?, bluez::BUS_NAME)?))
    }

    fn set_powered(&mut self, adapter: &str, powered: bool) -> Result<(), Fault> {
        self.set(adapter, bluez::ADAPTER_INTERFACE, bluez::ADAPTER_POWERED, powered)
    }

    fn start_discovery(&mut self, adapter: &str) -> Result<(), Fault> {
        call(
            &self.quick()?,
            adapter,
            bluez::ADAPTER_INTERFACE,
            bluez::ADAPTER_START_DISCOVERY,
            &(),
        )
    }

    fn stop_discovery(&mut self, adapter: &str) {
        let stopped = self.quick().and_then(|quick| {
            call(
                &quick,
                adapter,
                bluez::ADAPTER_INTERFACE,
                bluez::ADAPTER_STOP_DISCOVERY,
                &(),
            )
        });
        if stopped.is_err()
            && let Some(quick) = self.quick.take()
        {
            let _ = quick.close();
        }
    }

    fn register_agent(&mut self, device: &str) -> Result<(), Fault> {
        let agent = Agent {
            device: device.to_owned(),
        };
        let slow = (self.connect)(SLOW_LIMIT, Some(agent))?;
        self.slow = Some(slow.clone());
        let answer = call_apart(
            slow,
            bluez::AGENT_MANAGER_PATH.to_owned(),
            bluez::AGENT_MANAGER_INTERFACE,
            bluez::AGENT_MANAGER_REGISTER_AGENT,
            (object(AGENT_PATH)?, bluez::AGENT_CAPABILITY_NO_INPUT_NO_OUTPUT),
        )?;
        wait_for(&answer, self.agent_limit).unwrap_or(Err(Fault::TimedOut))
    }

    fn unregister_agent(&mut self) {
        self.answer = None;
        let Some(slow) = self.slow.take() else { return };
        if let Ok(path) = ObjectPath::try_from(AGENT_PATH) {
            let _ = zbus::blocking::Proxy::new(
                &slow,
                bluez::BUS_NAME,
                bluez::AGENT_MANAGER_PATH,
                bluez::AGENT_MANAGER_INTERFACE,
            )
            .and_then(|manager| manager.call_noreply(bluez::AGENT_MANAGER_UNREGISTER_AGENT, &(path,)));
        }
        let _ = slow.close();
    }

    fn trust(&mut self, device: &str) -> Result<(), Fault> {
        self.set(device, bluez::DEVICE_INTERFACE, bluez::DEVICE_TRUSTED, true)
    }

    fn begin(&mut self, device: &str, asked: DeviceCall) -> Result<(), Fault> {
        let method = match asked {
            DeviceCall::Pair => bluez::DEVICE_PAIR,
            DeviceCall::Connect => bluez::DEVICE_CONNECT,
            DeviceCall::Disconnect => bluez::DEVICE_DISCONNECT,
        };
        let slow = self.slow()?;
        self.answer = Some(call_apart(
            slow,
            device.to_owned(),
            bluez::DEVICE_INTERFACE,
            method,
            (),
        )?);
        Ok(())
    }

    fn answer(&mut self, wait: Duration) -> Option<Result<(), Fault>> {
        wait_for(self.answer.as_ref()?, wait)
    }

    fn give_up(&mut self, device: &str, asked: DeviceCall) {
        let method = match asked {
            DeviceCall::Pair => bluez::DEVICE_CANCEL_PAIRING,
            DeviceCall::Connect => bluez::DEVICE_DISCONNECT,
            DeviceCall::Disconnect => return,
        };
        let _ = self
            .quick()
            .and_then(|quick| call(&quick, device, bluez::DEVICE_INTERFACE, method, &()));
    }

    fn remove(&mut self, adapter: &str, device: &str) -> Result<(), Fault> {
        call(
            &self.quick()?,
            adapter,
            bluez::ADAPTER_INTERFACE,
            bluez::ADAPTER_REMOVE_DEVICE,
            &(object(device)?,),
        )
    }

    fn pause(&mut self, time: Duration) {
        thread::sleep(time);
    }
}

impl Drop for Bus {
    fn drop(&mut self) {
        for connection in self.slow.take().into_iter().chain(self.quick.take()) {
            let _ = connection.close();
        }
    }
}

#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum AgentError {
    Rejected(String),
}

struct Agent {
    device: String,
}

impl Agent {
    fn answer(&self, device: &ObjectPath<'_>) -> Result<(), AgentError> {
        if device.as_str() == self.device {
            Ok(())
        } else {
            Err(AgentError::Rejected("Another device is being paired.".into()))
        }
    }
}

#[zbus::interface(name = "org.bluez.Agent1")]
impl Agent {
    fn release(&self) {}

    fn request_confirmation(&self, device: ObjectPath<'_>, _passkey: u32) -> Result<(), AgentError> {
        self.answer(&device)
    }

    fn request_authorization(&self, device: ObjectPath<'_>) -> Result<(), AgentError> {
        self.answer(&device)
    }

    fn authorize_service(&self, device: ObjectPath<'_>, _uuid: String) -> Result<(), AgentError> {
        self.answer(&device)
    }

    fn cancel(&self) {}
}

#[cfg(test)]
mod tests;
