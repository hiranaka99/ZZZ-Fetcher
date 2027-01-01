use std::{
    alloc::Layout,
    ffi::{OsString, c_void},
    os::windows::ffi::OsStringExt,
    ptr::slice_from_raw_parts,
    sync::{
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    time::Duration,
};

use c_api::{PacketMonitorDataSourceList, PacketMonitorPacketType};
use log::{debug, error, info, trace, warn};
use windows::w;

use crate::{
    CaptureBackend, Packet, PacketPayload, filter::PktMonFilter, util::install_shutdown_hook,
};

mod c_api;
mod c_filter;
mod queue;

/// Waiting packets, beyond what Windows buffers itself.
const QUEUE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug)]
struct MonitorContext {
    sender: queue::Sender,
    missed_reads: AtomicU64,
    missed_writes: AtomicU64,
    ended: AtomicBool,

    #[cfg(feature = "tokio")]
    notify: Option<std::sync::Weak<tokio::sync::Notify>>,
}

type UserContext = *mut MonitorContext;

#[derive(Debug)]
pub struct RealTimeBackend {
    api: c_api::PacketMonitorApi,

    handle: c_api::PacketMonitorHandle,
    session: c_api::PacketMonitorSession,
    stream: c_api::PacketMonitorRealTimeStream,

    receiver: queue::Receiver,

    #[allow(dead_code)]
    context: Box<MonitorContext>,

    #[cfg(feature = "tokio")]
    notify: Option<std::sync::Arc<tokio::sync::Notify>>,

    loaded: bool,
    network_interfaces_only: bool,
}

extern "system" fn event_callback(
    context: *mut c_void,
    event_info: *const c_api::PacketMonitorStreamEventInfo,
    event_kind: c_api::PacketMonitorStreamEventKind,
) {
    if matches!(
        event_kind,
        c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventStopped
            | c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventFatalError
    ) && let Some(context) = unsafe { (context as UserContext).as_ref() }
    {
        context.ended.store(true, Ordering::Relaxed);
    }
    match event_kind {
        c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventStarted => {
            let info = unsafe { &(*event_info).stream_start_info };
            debug!(
                "Packet monitor stream started with buffer size {} and truncation size {}",
                info.packet_buffer_size_in_bytes, info.truncation_size
            );
        }
        c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventStopped => {
            let info = unsafe { &(*event_info).stream_stop_info };
            if info.is_fatal_error {
                error!(
                    "Fatal packet monitor stream error with reason: {}",
                    info.reason
                );
            } else {
                debug!("Packet monitor stream stopped with reason: {}", info.reason);
            }
        }
        c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventFatalError => {
            error!("Fatal packet monitor stream event");
        }
        c_api::PacketMonitorStreamEventKind::PacketMonitorStreamEventProcessInfo => {
            let info = unsafe { &(*event_info).stream_process_info };
            if info.is_warning {
                warn!(
                    "Packet monitor stream warning reason: {}, packet length: {}",
                    info.reason, info.packet_length
                );
            } else {
                error!(
                    "Packet monitor stream error reason: {}, packet length: {}",
                    info.reason, info.packet_length
                );
            }
        }
    }
}

extern "system" fn data_callback(
    context: *mut c_void,
    data: *const c_api::PacketMonitorStreamDataDescriptor,
) {
    let start = std::time::Instant::now();
    let context = unsafe { &*(context as UserContext) };

    let descriptor = unsafe { &(*data) };

    let metadata: &c_api::PacketMonitorStreamMetadata = unsafe {
        &*(descriptor.data.add(descriptor.metadata_offset as usize)
            as *const c_api::PacketMonitorStreamMetadata)
    };

    trace!("Packet type: {:?}", metadata.packet_type);

    if descriptor.missed_packet_write_count > 0 {
        context.missed_writes.fetch_add(
            u64::from(descriptor.missed_packet_write_count),
            Ordering::Relaxed,
        );
    }

    if descriptor.missed_packet_read_count > 0 {
        context.missed_reads.fetch_add(
            u64::from(descriptor.missed_packet_read_count),
            Ordering::Relaxed,
        );
    }

    let packet_payload =
        unsafe { (descriptor.data as *const u8).add(descriptor.packet_offset as usize) };
    let packet_payload = slice_from_raw_parts(packet_payload, descriptor.packet_length as usize);
    let mut packet_payload_vector = Vec::new();
    packet_payload_vector.extend_from_slice(unsafe { &*packet_payload });

    // trace!("Cloned time: {:?}", start.elapsed().as_nanos());

    let packet = Packet {
        component_id: metadata.component_id,
        payload: match PacketMonitorPacketType::try_from(metadata.packet_type) {
            Ok(packet_type) => match packet_type {
                PacketMonitorPacketType::PktMonPayload_Unknown => {
                    PacketPayload::Unknown(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_Ethernet => {
                    PacketPayload::Ethernet(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_WiFi => {
                    PacketPayload::WiFi(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_IP => {
                    PacketPayload::IP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_HTTP => {
                    PacketPayload::HTTP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_TCP => {
                    PacketPayload::TCP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_UDP => {
                    PacketPayload::UDP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_ARP => {
                    PacketPayload::ARP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_ICMP => {
                    PacketPayload::ICMP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_ESP => {
                    PacketPayload::ESP(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_AH => {
                    PacketPayload::AH(packet_payload_vector)
                }
                PacketMonitorPacketType::PktMonPayload_L4Payload => {
                    PacketPayload::L4Payload(packet_payload_vector)
                }
            },
            Err(()) => PacketPayload::Unknown(packet_payload_vector),
        },
    };

    // let sender = context.sender.clone();
    // trace!("lock time: {:?}", start.elapsed().as_nanos());
    // Never wait or unwind across the native callback boundary.
    if !context.sender.send(packet) {
        context.missed_reads.fetch_add(1, Ordering::Relaxed);
    }
    // trace!("send time: {:?}", start.elapsed().as_nanos());

    #[cfg(feature = "tokio")]
    if let Some(ref notify) = context.notify {
        if let Some(notify) = notify.upgrade() {
            notify.notify_one();
        }
    }

    trace!("Total time: {:?}", start.elapsed().as_nanos());
}

impl RealTimeBackend {
    pub fn new() -> std::io::Result<Self> {
        Self::open(false, true)
    }

    pub fn new_network_interfaces() -> std::io::Result<Self> {
        Self::open(true, true)
    }

    /// For a service. Windows sends console logoff events to services for any
    /// user, so the hook would close handles that are still in use.
    pub fn new_network_interfaces_without_hook() -> std::io::Result<Self> {
        Self::open(true, false)
    }

    pub fn network_interfaces_only(&self) -> bool {
        self.network_interfaces_only
    }

    pub fn ended(&self) -> bool {
        self.context.ended.load(Ordering::Relaxed)
    }

    pub fn loss(&self) -> crate::CaptureLoss {
        crate::CaptureLoss {
            missed_reads: self.context.missed_reads.load(Ordering::Relaxed),
            missed_writes: self.context.missed_writes.load(Ordering::Relaxed),
        }
    }

    fn open(network_interfaces_only: bool, shutdown_hook: bool) -> std::io::Result<Self> {
        let api = c_api::PacketMonitorApi::new()?;

        #[cfg(feature = "tokio")]
        let notify = Some(std::sync::Arc::new(tokio::sync::Notify::new()));

        let mut handle = c_api::PacketMonitorHandle::default();
        (api.initialize)(
            c_api::PACKETMONITOR_API_VERSION,
            std::ptr::null_mut(),
            &mut handle,
        )
        .ok()?;
        trace!("Initialized handle {:?}", handle);

        let mut session = c_api::PacketMonitorSession::default();
        (api.create_live_session)(handle, w!("PktMon Rust"), &mut session).ok()?;

        trace!("Created session {:?}", session);

        let (sender, receiver) = queue::queue(QUEUE_BYTES);

        let context_box = Box::new(MonitorContext {
            sender,
            missed_reads: AtomicU64::new(0),
            missed_writes: AtomicU64::new(0),
            ended: AtomicBool::new(false),

            #[cfg(feature = "tokio")]
            notify: notify.clone().map(|n| std::sync::Arc::downgrade(&n)),
        });
        let context_ptr = &*context_box as *const _;

        let stream_config = c_api::PacketMonitorRealTimeStreamConfiguration {
            user_context: context_ptr as *mut c_void,
            event_callback: event_callback as *mut _,
            data_callback: data_callback as *mut _,
            buffer_size_multiplier: 10, // Idk if this is a good default
            truncation_size: 9000,      // Max value
        };

        let mut stream = c_api::PacketMonitorRealTimeStream::default();
        (api.create_realtime_stream)(handle, &stream_config, &mut stream).ok()?;

        trace!("Created stream {:?}", stream);

        // Own the handles before fallible source selection so failures clean
        // up through Drop before Capture retries compatibility mode.
        let backend = RealTimeBackend {
            api,
            handle,
            session,
            stream,
            context: context_box,
            receiver,
            #[cfg(feature = "tokio")]
            notify,
            loaded: true,
            network_interfaces_only,
        };
        if network_interfaces_only {
            backend.select_network_interfaces()?;
        }

        if shutdown_hook {
            install_shutdown_hook(move || {
                if let Ok(api) = c_api::PacketMonitorApi::new() {
                    (api.close_realtime_stream)(stream);
                    (api.close_session_handle)(session);
                    (api.uninitialize)(handle);
                }
            });
        }

        (backend.api.attach_output_to_session)(session, stream).ok()?;
        Ok(backend)
    }

    fn select_network_interfaces(&self) -> std::io::Result<()> {
        use c_api::PacketMonitorDataSourceKind::PacketMonitorDataSourceKindNetworkInterface;
        // SIZE_T is pointer-sized in the Windows API. A u32 output here
        // corrupts memory on 64-bit Windows.
        let mut bytes_needed = 0usize;
        let first = (self.api.enum_data_sources)(
            self.handle,
            PacketMonitorDataSourceKindNetworkInterface,
            false,
            0,
            &mut bytes_needed,
            std::ptr::null_mut(),
        );
        if bytes_needed == 0 {
            first.ok()?;
        }
        for _ in 0..3 {
            if !(std::mem::size_of::<PacketMonitorDataSourceList>()..=16 * 1024 * 1024)
                .contains(&bytes_needed)
            {
                return Err(std::io::Error::other("invalid PktMon source list size"));
            }
            // usize storage supplies the pointer/union alignment required by
            // the native variable-length list, and frees on every exit path.
            let mut storage = vec![0usize; bytes_needed.div_ceil(std::mem::size_of::<usize>())];
            let capacity = storage.len() * std::mem::size_of::<usize>();
            let list = storage.as_mut_ptr().cast::<PacketMonitorDataSourceList>();
            let result = (self.api.enum_data_sources)(
                self.handle,
                PacketMonitorDataSourceKindNetworkInterface,
                false,
                capacity,
                &mut bytes_needed,
                list,
            );
            if bytes_needed > capacity {
                continue;
            }
            result.ok()?;
            let count = unsafe { (*list).num_data_sources as usize };
            let header = std::mem::offset_of!(PacketMonitorDataSourceList, data_sources);
            if count == 0 || count > (capacity - header) / std::mem::size_of::<usize>() {
                return Err(std::io::Error::other("no usable PktMon network interfaces"));
            }
            let sources =
                unsafe { std::slice::from_raw_parts((*list).data_sources.as_ptr(), count) };
            for &source in sources {
                // Entries point into the enumeration's caller-owned buffer.
                let start = storage.as_ptr() as usize;
                let address = source as usize;
                if address < start
                    || address
                        .checked_add(std::mem::size_of::<
                            c_api::PacketMonitorDataSourceSpecification,
                        >())
                        .is_none_or(|end| end > start + capacity)
                {
                    return Err(std::io::Error::other("invalid PktMon source entry"));
                }
                (self.api.add_single_data_source_to_session)(self.session, source).ok()?;
            }
            return Ok(());
        }
        Err(std::io::Error::other("PktMon source list kept changing"))
    }

    // TODO: Expose this in the API, allow for filtering components
    #[allow(dead_code)]
    fn list_data_sources(
        &self,
    ) -> std::io::Result<Vec<c_api::PacketMonitorDataSourceSpecification>> {
        let mut bytes_needed = 0;

        (self.api.enum_data_sources)(
            self.handle,
            c_api::PacketMonitorDataSourceKind::PacketMonitorDataSourceKindAll,
            true,
            0,
            &mut bytes_needed,
            std::ptr::null_mut(),
        )
        .ok()?;

        let align = std::mem::align_of::<PacketMonitorDataSourceList>();
        let layout = Layout::from_size_align(bytes_needed as usize, align).unwrap();
        let buffer: *mut PacketMonitorDataSourceList =
            unsafe { std::alloc::alloc_zeroed(layout).cast() };

        trace!("Bytes needed: {}, align: {}", bytes_needed, align);

        (self.api.enum_data_sources)(
            self.handle,
            c_api::PacketMonitorDataSourceKind::PacketMonitorDataSourceKindAll,
            true,
            bytes_needed,
            &mut bytes_needed,
            buffer,
        )
        .ok()?;

        let buf_as_slice = slice_from_raw_parts(buffer as *const u8, bytes_needed as usize);
        let mut vec = Vec::<u8>::new();
        vec.extend_from_slice(unsafe { &*buf_as_slice });
        trace!(
            "Buffer hexdump: {:?}",
            vec.iter()
                .map(|b| format!("{:02x}", b))
                .collect::<Vec<String>>()
                .join(" ")
        );

        let mut result_vec = Vec::<c_api::PacketMonitorDataSourceSpecification>::new();

        unsafe {
            let data_sources = &*buffer;

            trace!("Data sources: {:?}", data_sources);

            for i in 0..data_sources.num_data_sources {
                let data_source = {
                    let ptrptr = data_sources.data_sources.as_ptr();
                    &**(ptrptr.add(i as usize))
                };

                let name = OsString::from_wide(
                    &data_source.name[..data_source
                        .name
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(data_source.name.len())],
                );
                let description = OsString::from_wide(
                    &data_source.description[..data_source
                        .description
                        .iter()
                        .position(|&c| c == 0)
                        .unwrap_or(data_source.description.len())],
                );

                trace!(
                    "Data source: {:?} - {:?} - id: {} - secondary_id: {} - parent_id: {} - is_present: {}",
                    name,
                    description,
                    data_source.id,
                    data_source.secondary_id,
                    data_source.parent_id,
                    data_source.is_present
                );

                result_vec.push(data_source.clone());
            }
        };

        unsafe {
            std::alloc::dealloc(buffer.cast(), layout);
        }

        Ok(result_vec)
    }
}

impl CaptureBackend for RealTimeBackend {
    fn start(&mut self) -> std::io::Result<()> {
        info!("Setting session active");
        (self.api.set_session_active)(self.session, true).ok()?;

        Ok(())
    }

    fn stop(&mut self) -> std::io::Result<()> {
        info!("Setting session inactive");
        (self.api.set_session_active)(self.session, false).ok()?;

        Ok(())
    }

    fn unload(&mut self) -> std::io::Result<()> {
        if self.loaded {
            debug!("Closing stream");
            (self.api.close_realtime_stream)(self.stream);

            debug!("Closing session");
            (self.api.close_session_handle)(self.session);

            debug!("Uninitializing");
            (self.api.uninitialize)(self.handle);

            self.loaded = false;
        }

        Ok(())
    }

    fn add_filter(&mut self, filter: PktMonFilter) -> std::io::Result<()> {
        info!("Adding filter");
        (self.api.add_capture_constraint)(self.session, &filter.into()).ok()?;

        Ok(())
    }

    fn next_packet(&self) -> Result<Packet, mpsc::RecvError> {
        debug!("Receiving packet");
        self.receiver.recv()
    }

    fn next_packet_timeout(&self, timeout: Duration) -> Result<Packet, mpsc::RecvTimeoutError> {
        debug!("Receiving packet with timeout");
        self.receiver.recv_timeout(timeout)
    }

    fn try_next_packet(&self) -> Result<Packet, mpsc::TryRecvError> {
        self.receiver.try_recv()
    }

    #[cfg(feature = "tokio")]
    fn notify(&self) -> Option<std::sync::Arc<tokio::sync::Notify>> {
        self.notify.clone()
    }
}

impl Drop for RealTimeBackend {
    fn drop(&mut self) {
        self.unload().unwrap();
    }
}
