# drivers

Active workspace crate (`drivers/`): in-tree hardware & virtual device drivers:
- `ps2`: PS/2 Set-2 keyboard + 3-byte mouse decoder & IRQ1/IRQ12 handlers
- `ramdisk`: RAM-backed `fs::BlockDevice` + IRP adapter
- `virtio_blk`: Modern VirtIO-Blk PCI transport (`VERSION_1|FLUSH`) + `BlockIrpDriver`
- `virtio_net`: Modern VirtIO-Net PCI transport (`VERSION_1|MAC`, 16-deep RX/TX virtqueues)
- `nvme`: NVMe PCI capability probe (MMIO/queues planned post-v1.0)

