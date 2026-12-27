use core::cell::RefCell;

use embassy_time::{Duration, Timer};
use trouble_host::attribute::Characteristic;
use trouble_host::gatt::NotificationListener;
use trouble_host::prelude::Uuid;
use variegated_scale_codec::simple::{Model, Writes};
use variegated_trouble_connection_manager::{
    Connection, Controller, GattClient, PacketPool, Stack,
};

use super::uuid;
use crate::NOTIF_MTU;

/// What can go wrong between connecting and the first weight.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "defmt", derive(defmt::Format))]
pub enum Error {
    /// The GATT client could not be created.
    GattError,
    /// The scale does not offer the service this model uses, so it is probably another model.
    ServiceNotFound,
    /// The service is there and one of its characteristics is not.
    CharacteristicNotFound,
    /// The scale refused the subscription.
    SubscribeFailed,
    /// A command could not be written.
    WriteFailed,
}

/// Raw notifications from one of these scales. Decoding is the codec's job.
pub struct SimpleNotificationStream<'a> {
    listener: NotificationListener<'a, NOTIF_MTU>,
}

impl SimpleNotificationStream<'_> {
    /// Wait for the next notification and hand its bytes to `decode`.
    ///
    /// A closure rather than a returned slice, because the bytes belong to the notification and
    /// that ends with this call.
    pub async fn next<R>(&mut self, decode: impl FnOnce(&[u8]) -> R) -> R {
        let notification = self.listener.next().await;
        decode(notification.as_ref())
    }
}

/// GATT client for one connected scale.
pub struct SimpleGattClient<'a, C: Controller, P: PacketPool> {
    client: GattClient<'a, C, P, 10>,
    model: Model,
    /// Where commands go, once discovery has found it. `None` for a scale that takes none.
    write: RefCell<Option<Characteristic<Uuid>>>,
}

impl<'a, C: Controller, P: PacketPool> SimpleGattClient<'a, C, P> {
    /// Create a client. The caller keeps `conn` alive for as long as this is in use.
    pub async fn new(
        stack: &'a Stack<'a, C, P>,
        conn: &Connection<'a, P>,
        model: Model,
    ) -> Result<Self, Error> {
        let client = GattClient::<C, P, 10>::new(stack, conn)
            .await
            .map_err(|_| Error::GattError)?;
        Ok(Self {
            client,
            model,
            write: RefCell::new(None),
        })
    }

    /// The client's own task, which must run beside every other call here.
    pub async fn task(&self) -> Result<(), trouble_host::BleHostError<C::Error>> {
        self.client.task().await
    }

    /// Find the scale's service and subscribe to its weights.
    pub async fn subscribe(&self) -> Result<SimpleNotificationStream<'_>, Error> {
        let info = self.model.info();
        let services = self
            .client
            .services_by_uuid(&uuid(info.service))
            .await
            .map_err(|_| Error::ServiceNotFound)?;
        let service = services.first().ok_or(Error::ServiceNotFound)?.clone();

        // The command characteristic first: a scale that streams weights but cannot be tared
        // should fail here and say so, not at the first shot.
        if let Some(id) = info.write {
            let found = self
                .client
                .characteristic_by_uuid(&service, &uuid(id))
                .await
                .map_err(|_| Error::CharacteristicNotFound)?;
            *self.write.borrow_mut() = Some(found);
        }

        let notify: Characteristic<Uuid> = self
            .client
            .characteristic_by_uuid(&service, &uuid(info.notify))
            .await
            .map_err(|_| Error::CharacteristicNotFound)?;
        let listener = self
            .client
            .subscribe(&notify, false)
            .await
            .map_err(|_| Error::SubscribeFailed)?;
        Ok(SimpleNotificationStream { listener })
    }

    /// Send commands in order, waiting before each one as long as the codec asks.
    pub async fn write(&self, writes: &Writes) -> Result<(), Error> {
        if writes.is_empty() {
            return Ok(());
        }
        // Cloned out so the borrow is not held across an await.
        let target = self.write.borrow().clone().ok_or(Error::WriteFailed)?;
        for write in writes.iter() {
            if write.delay_ms > 0 {
                Timer::after(Duration::from_millis(write.delay_ms as u64)).await;
            }
            let sent = if self.model.info().write_with_response {
                self.client
                    .write_characteristic(&target, write.as_bytes())
                    .await
                    .is_ok()
            } else {
                self.client
                    .write_characteristic_without_response(&target, write.as_bytes())
                    .await
                    .is_ok()
            };
            if !sent {
                return Err(Error::WriteFailed);
            }
        }
        Ok(())
    }
}
