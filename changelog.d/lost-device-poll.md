+++
category = "bug-fixes"
area = "general"
+++

`Device::poll` and `Instance::poll_all` no longer panic when the backend loses the device, as a GLES context that stays locked past its timeout does. The poll completes each submission, and the device lost callback reports the loss. `util::DeviceExt::create_buffer_init` on a lost device returns an invalid buffer, as `create_buffer` does, instead of a panic.
