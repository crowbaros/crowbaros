// SPDX-License-Identifier: MIT
#![cfg(test)]

use std::collections::HashMap;
use zbus::message::{Header, PrimaryHeader, Type};
use zvariant::{
    BE, LE, ObjectPath, Value,
    serialized::{Context, Data},
    to_bytes,
};

#[test]
fn unknown_fields_leave_the_known_fields_on_either_side_intact() {
    for endian in [LE, BE] {
        let mut primary = PrimaryHeader::new(Type::MethodCall, 0);
        primary.set_endian_sig(endian.into());
        let path = ObjectPath::try_from("/org/zbus/Test").unwrap();
        let mut fields = vec![(1u8, Value::from(&path))];
        fields.extend((10..=u8::MAX).map(|code| (code, Value::from("a"))));
        fields.extend([
            (10, Value::from(7u32)),
            (0x80, Value::Value(Box::new(Value::from(7u32)))),
            (0xff, Value::from(HashMap::from([("Answer", 42u32)]))),
            (10, Value::from(vec![1u8, 2, 3])),
            (3, Value::from("Ping")),
        ]);
        let data = to_bytes(Context::new_dbus(endian, 0), &(primary, fields)).unwrap();
        let (header, length) = data.deserialize::<Header<'_>>().unwrap();
        assert_eq!(length, data.bytes().len());
        assert_eq!(header.path(), Some(&path));
        assert_eq!(header.member().unwrap(), "Ping");
    }
}

#[test]
fn field_code_zero_remains_invalid() {
    let primary = PrimaryHeader::new(Type::MethodCall, 0);
    let context = Context::new_dbus(primary.endian_sig().into(), 0);
    let fields = vec![(0u8, Value::from("a"))];
    let data = to_bytes(context, &(primary, fields)).unwrap();
    assert!(data.deserialize::<Header<'_>>().is_err());
}

#[test]
fn unknown_flags_are_ignored_and_known_flags_survive_the_wire_round_trip() {
    let context = Context::new_dbus(LE, 0);
    for flags in 0..=u8::MAX {
        let bytes = [b'l', 1, flags, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0, 0];
        let data = Data::new(&bytes[..], context);
        let (header, _) = data.deserialize::<Header<'_>>().unwrap();
        let mut expected = bytes;
        expected[2] = flags & 0x07;
        assert_eq!(header.primary().flags().bits(), expected[2]);
        assert_eq!(to_bytes(context, &header).unwrap().bytes(), expected);
    }
}
