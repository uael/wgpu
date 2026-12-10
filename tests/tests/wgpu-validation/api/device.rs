/// Test that if another error occurs reentrantly in the [`wgpu::Device::on_uncaptured_error`]
/// handler, this does not result in a deadlock (as a previous implementation would have had).
#[cfg(not(target_family = "wasm"))] // test needs wgpu::Device: Send + Sync to achieve reentrance
#[test]
fn recursive_uncaptured_error() {
    use std::sync::atomic::{AtomicU32, Ordering::Relaxed};
    use std::sync::Arc;

    const ERRONEOUS_TEXTURE_DESC: wgpu::TextureDescriptor = wgpu::TextureDescriptor {
        label: None,
        size: wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 10,
        },
        mip_level_count: 0,
        sample_count: 0,
        dimension: wgpu::TextureDimension::D2,
        format: wgpu::TextureFormat::Rgba8UnormSrgb,
        usage: wgpu::TextureUsages::COPY_SRC,
        view_formats: &[],
        texture_binding_view_dimension: None,
    };

    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());

    let errors_seen: Arc<AtomicU32> = Arc::default();
    let handler = Arc::new({
        let errors_seen = errors_seen.clone();
        let device = device.clone();
        move |_error| {
            let previous_count = errors_seen.fetch_add(1, Relaxed);
            if previous_count == 0 {
                // Trigger another error recursively
                _ = device.create_texture(&ERRONEOUS_TEXTURE_DESC);
            }
        }
    });

    // Trigger one error which will call the handler
    device.on_uncaptured_error(handler);
    _ = device.create_texture(&ERRONEOUS_TEXTURE_DESC);

    assert_eq!(errors_seen.load(Relaxed), 2);
}

/// A device that is lost makes no buffer, and `create_buffer_init` gives the invalid buffer, as
/// `create_buffer` does, instead of a panic.
#[test]
fn create_buffer_init_on_a_lost_device() {
    use wgpu::util::DeviceExt as _;

    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    device.destroy();

    let _ = device.create_buffer_init(&wgpu::util::BufferInitDescriptor {
        label: None,
        contents: &[1; 16],
        usage: wgpu::BufferUsages::UNIFORM,
    });
}

/// A map that waits when its device is lost fails: a lost device may not have run the work that
/// the map waited for.
#[test]
fn a_lost_device_fails_its_waiting_maps() {
    let (device, _queue) = wgpu::Device::noop(&wgpu::DeviceDescriptor::default());
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: 16,
        usage: wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let (sender, mapped) = std::sync::mpsc::channel();
    buffer.map_async(wgpu::MapMode::Read, .., move |result| {
        sender.send(result).unwrap();
    });
    device.destroy();
    device.poll(wgpu::PollType::wait_indefinitely()).unwrap();

    assert!(mapped.try_recv().expect("the map ended").is_err());
}

/// A GL device whose context another thread holds past the lock's timeout is lost, and a poll of
/// it reports no error: the device lost callback tells the loss, and the poll does not panic.
///
/// The test needs an EGL with a GL driver, as Mesa's llvmpipe gives on a Mac
/// (`DYLD_FALLBACK_LIBRARY_PATH=/opt/homebrew/lib`). It skips with no GL adapter.
#[cfg(not(any(windows, target_family = "wasm")))]
#[test]
fn poll_of_a_gl_device_lost_to_the_context_lock() {
    use std::sync::{
        atomic::{AtomicBool, Ordering::Relaxed},
        Arc,
    };

    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::GL,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let Ok(adapter) = pollster::block_on(instance.request_adapter(&Default::default())) else {
        eprintln!("no GL adapter, skipped");
        return;
    };
    let (device, _queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: wgpu::Limits::downlevel_webgl2_defaults(),
        ..Default::default()
    }))
    .expect("a device");
    let lost = Arc::new(AtomicBool::new(false));
    device.set_device_lost_callback({
        let lost = lost.clone();
        move |_reason, _message| lost.store(true, Relaxed)
    });

    let (held, release) = std::sync::mpsc::channel::<()>();
    std::thread::scope(|scope| {
        scope.spawn(|| {
            let hal = unsafe { device.as_hal::<wgpu::hal::api::Gles>() }.expect("a GL device");
            let _lock = hal.context().lock();
            held.send(()).expect("the test waits");
            // Longer than the lock's timeout, so the poll waits past it.
            std::thread::sleep(std::time::Duration::from_secs(8));
        });
        release.recv().expect("the lock is held");
        device
            .poll(wgpu::PollType::Poll)
            .expect("a poll of a lost device");
    });

    assert!(lost.load(Relaxed), "the device did not tell its loss");
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("a poll of a lost device");
}
