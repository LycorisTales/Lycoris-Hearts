"""Bounded stdout feed of Windows desktop-composition timing changes."""

import ctypes
import sys
import time


class UnsignedRatio(ctypes.Structure):
    _fields_ = [("numerator", ctypes.c_uint32), ("denominator", ctypes.c_uint32)]


class DwmTimingInfo(ctypes.Structure):
    _pack_ = 1
    _fields_ = [
        ("size", ctypes.c_uint32),
        ("rate_refresh", UnsignedRatio),
        ("qpc_refresh_period", ctypes.c_uint64),
        ("rate_compose", UnsignedRatio),
        ("qpc_vblank", ctypes.c_uint64),
        ("refresh", ctypes.c_uint64),
        ("dx_refresh", ctypes.c_uint32),
        ("qpc_compose", ctypes.c_uint64),
        ("frame", ctypes.c_uint64),
        ("dx_present", ctypes.c_uint32),
        ("refresh_frame", ctypes.c_uint64),
        ("frame_submitted", ctypes.c_uint64),
        ("dx_present_submitted", ctypes.c_uint32),
        ("frame_confirmed", ctypes.c_uint64),
        ("dx_present_confirmed", ctypes.c_uint32),
        ("refresh_confirmed", ctypes.c_uint64),
        ("dx_refresh_confirmed", ctypes.c_uint32),
        ("frames_late", ctypes.c_uint64),
        ("frames_outstanding", ctypes.c_uint32),
        ("frame_displayed", ctypes.c_uint64),
        ("qpc_frame_displayed", ctypes.c_uint64),
        ("refresh_frame_displayed", ctypes.c_uint64),
        ("frame_complete", ctypes.c_uint64),
        ("qpc_frame_complete", ctypes.c_uint64),
        ("frame_pending", ctypes.c_uint64),
        ("qpc_frame_pending", ctypes.c_uint64),
        ("frames_displayed", ctypes.c_uint64),
        ("frames_complete", ctypes.c_uint64),
        ("frames_pending", ctypes.c_uint64),
        ("frames_available", ctypes.c_uint64),
        ("frames_dropped", ctypes.c_uint64),
        ("frames_missed", ctypes.c_uint64),
        ("refresh_next_displayed", ctypes.c_uint64),
        ("refresh_next_presented", ctypes.c_uint64),
        ("refreshes_displayed", ctypes.c_uint64),
        ("refreshes_presented", ctypes.c_uint64),
        ("refresh_started", ctypes.c_uint64),
        ("pixels_received", ctypes.c_uint64),
        ("pixels_drawn", ctypes.c_uint64),
        ("buffers_empty", ctypes.c_uint64),
    ]


if ctypes.sizeof(UnsignedRatio) != 8:
    raise RuntimeError("UNSIGNED_RATIO ABI mismatch")
if ctypes.sizeof(DwmTimingInfo) != 292 or DwmTimingInfo.refresh.offset != 36:
    raise RuntimeError("DWM_TIMING_INFO packed Windows SDK ABI mismatch")

dwm_timing = ctypes.WinDLL("dwmapi").DwmGetCompositionTimingInfo
dwm_timing.argtypes = [ctypes.c_void_p, ctypes.POINTER(DwmTimingInfo)]
dwm_timing.restype = ctypes.c_int32

last_vblank = -1
while True:
    timing = DwmTimingInfo()
    timing.size = ctypes.sizeof(timing)
    result = dwm_timing(None, ctypes.byref(timing))
    if result < 0:
        raise OSError(f"DwmGetCompositionTimingInfo failed with HRESULT 0x{result & 0xFFFFFFFF:08X}")
    # On the measured host cRefresh advances on each query, including several
    # queries sharing one qpcVBlank. Emit actual composition timestamp changes,
    # retaining cRefresh only as diagnostic data rather than a refresh clock.
    if timing.qpc_vblank != last_vblank:
        print(f"{timing.refresh},{timing.qpc_vblank}", flush=True)
        last_vblank = timing.qpc_vblank
    time.sleep(0.0005)
