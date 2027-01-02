/* SPDX-License-Identifier: GPL-2.0 WITH Linux-syscall-note */
#ifndef _UAPI_LINUX_USB_XHCI_RTB4_H
#define _UAPI_LINUX_USB_XHCI_RTB4_H

#include <linux/ioctl.h>
#include <linux/types.h>

#define XHCI_RTB4_CONTROL_BYTES 12
#define XHCI_RTB4_TRANSFER_BYTES 292
#define XHCI_RTB4_TRANSFER_MS 5000
#define XHCI_RTB4_BULK_IN_ENDPOINT 0x82
#define XHCI_RTB4_BULK_OUT_ENDPOINT 0x01
#define XHCI_RTB4_MAX_ENDPOINTS 8

enum xhci_rtb4_io_kind {
	XHCI_RTB4_CONTROL_OUT = 1,
	XHCI_RTB4_BULK_OUT,
	XHCI_RTB4_BULK_IN,
};

struct xhci_rtb4_io {
	__u32 kind;
	__u32 length;
	__u32 timeout_ms;
	__u8 data[XHCI_RTB4_TRANSFER_BYTES];
};

struct xhci_rtb4_endpoint {
	__u16 packet_bytes;
	__u8 address;
	__u8 attributes;
	__u8 interval;
	__u8 reserved;
};

enum xhci_rtb4_peer_kind {
	XHCI_RTB4_CAMERA_PEER = 1,
	XHCI_RTB4_BENCH_PEER,
};

struct xhci_rtb4_profile {
	__aligned_u64 epoch;
	__u8 configuration;
	__u8 interface_number;
	__u8 alternate_setting;
	__u8 interface_class;
	__u8 interface_subclass;
	__u8 interface_protocol;
	__u8 endpoint_count;
	__u8 peer_kind;
	struct xhci_rtb4_endpoint endpoints[XHCI_RTB4_MAX_ENDPOINTS];
};

#define XHCI_RTB4_IO _IOWR('X', 0x01, struct xhci_rtb4_io)
#define XHCI_RTB4_SEAL _IO('X', 0x02)
#define XHCI_RTB4_PROFILE _IOR('X', 0x03, struct xhci_rtb4_profile)

#endif
