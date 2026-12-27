//! One driver for every scale whose protocol is a table row.
//!
//! What differs between these scales -- ids, offsets, command bytes, keep-alives -- lives in
//! [`variegated_scale_codec::simple`], where it is tested. This module is only the radio half:
//! find the service, subscribe, write what the codec says to write.
//!
//! Unlike the ACAIA and BooKoo modules there is no reassembly here. Every one of these scales
//! sends a whole reading in one notification.

mod driver;

pub use driver::{Error, SimpleGattClient, SimpleNotificationStream};
pub use variegated_scale_codec::simple::{
    model_from_name, model_from_service, Id, Model, Op, Protocol, Reading, Writes,
};

use trouble_host::prelude::Uuid;

/// A codec id as the radio stack's own type.
pub fn uuid(id: Id) -> Uuid {
    match id {
        Id::Short(short) => Uuid::new_short(short),
        // The stack wants the least significant byte first, the way it goes over the air.
        Id::Long(long) => Uuid::new_long(long.to_le_bytes()),
    }
}

/// The scale that serves `service`, if it names exactly one.
pub fn model_from_uuid(service: &Uuid) -> Option<Model> {
    Model::ALL
        .into_iter()
        .find(|model| uuid(model.info().service) == *service)
        // Through the codec's own rule, because some services are shared by several makes and
        // it knows which of them say nothing.
        .and_then(|model| model_from_service(model.info().service))
}
