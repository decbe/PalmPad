// macOS screen/system-audio capture bridge for PalmPad.
//
// ScreenCaptureKit owns display capture and system-audio capture; VideoToolbox
// encodes the captured pixel buffers directly. This file stays deliberately
// thin: handles, callbacks and lock-protected rings live here, while the Rust
// backend owns watch channels, sequencing and lifecycle policy.

#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#import <CoreMedia/CoreMedia.h>
#import <CoreVideo/CoreVideo.h>
#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>

#include <stdatomic.h>
#include <stdint.h>
#include <stdlib.h>
#include <string.h>
#include <stdio.h>
#include <stdarg.h>
#include <pthread.h>
#include <os/lock.h>

// ---------------------------------------------------------------------------
// Diagnostics
// ---------------------------------------------------------------------------

static char gLastError[512];
static pthread_mutex_t gErrorLock = PTHREAD_MUTEX_INITIALIZER;

static void pm_set_error(const char *format, ...) {
    va_list args;
    va_start(args, format);
    pthread_mutex_lock(&gErrorLock);
    vsnprintf(gLastError, sizeof(gLastError), format, args);
    pthread_mutex_unlock(&gErrorLock);
    va_end(args);
}

const char *pm_mac_last_error(void) {
    return gLastError;
}

// ---------------------------------------------------------------------------
// Permissions and display helpers
// ---------------------------------------------------------------------------

int pm_mac_screen_capture_preflight(void) {
    return CGPreflightScreenCaptureAccess() ? 1 : 0;
}

int pm_mac_request_screen_capture(void) {
    return CGRequestScreenCaptureAccess() ? 1 : 0;
}

uint32_t pm_mac_main_display(void) {
    return (uint32_t)CGMainDisplayID();
}

int pm_mac_video_available(void) {
    if (@available(macOS 12.3, *)) {
        return 1;
    }
    return 0;
}

int pm_mac_display_pixel_size(uint32_t display_id, uint32_t *width, uint32_t *height) {
    CGDirectDisplayID did = (CGDirectDisplayID)display_id;
    if (did == 0 || !CGDisplayIsOnline(did)) {
        return 0;
    }
    if (width) *width = (uint32_t)CGDisplayPixelsWide(did);
    if (height) *height = (uint32_t)CGDisplayPixelsHigh(did);
    return 1;
}

uint32_t pm_mac_display_count(void) {
    uint32_t count = 0;
    if (CGGetOnlineDisplayList(0, NULL, &count) != kCGErrorSuccess) {
        return 0;
    }
    return count;
}

uint32_t pm_mac_display_id_at(uint32_t index) {
    uint32_t count = 0;
    if (CGGetOnlineDisplayList(0, NULL, &count) != kCGErrorSuccess || index >= count) {
        return 0;
    }
    CGDirectDisplayID ids[16];
    uint32_t max = count > 16 ? 16 : count;
    if (CGGetOnlineDisplayList(max, ids, &count) != kCGErrorSuccess) {
        return 0;
    }
    return index < max ? (uint32_t)ids[index] : 0;
}

int pm_mac_display_bounds(uint32_t display_id, double *x, double *y, double *w, double *h) {
    CGDirectDisplayID did = (CGDirectDisplayID)display_id;
    if (did == 0 || !CGDisplayIsOnline(did)) {
        return 0;
    }
    CGRect rect = CGDisplayBounds(did);
    if (x) *x = rect.origin.x;
    if (y) *y = rect.origin.y;
    if (w) *w = rect.size.width;
    if (h) *h = rect.size.height;
    return 1;
}

int pm_mac_cursor(uint32_t display_id, float *x, float *y, int *visible) {
    CGDirectDisplayID did = (CGDirectDisplayID)display_id;
    if (did == 0 || !CGDisplayIsOnline(did)) {
        if (x) *x = 0.0f;
        if (y) *y = 0.0f;
        if (visible) *visible = 0;
        return 0;
    }
    CGRect rect = CGDisplayBounds(did);
    CGEventRef event = CGEventCreate(NULL);
    CGPoint point = event ? CGEventGetLocation(event) : CGPointMake(-1.0, -1.0);
    if (event) CFRelease(event);
    BOOL inside = point.x >= rect.origin.x && point.y >= rect.origin.y &&
                  point.x < rect.origin.x + rect.size.width &&
                  point.y < rect.origin.y + rect.size.height;
    if (x) {
        *x = (float)((point.x - rect.origin.x) / (rect.size.width > 0 ? rect.size.width : 1.0));
        if (*x < 0.0f) *x = 0.0f;
        if (*x > 1.0f) *x = 1.0f;
    }
    if (y) {
        *y = (float)((point.y - rect.origin.y) / (rect.size.height > 0 ? rect.size.height : 1.0));
        if (*y < 0.0f) *y = 0.0f;
        if (*y > 1.0f) *y = 1.0f;
    }
    if (visible) *visible = inside ? 1 : 0;
    return 1;
}

// ---------------------------------------------------------------------------
// H.264 Annex-B conversion for VideoToolbox output
// ---------------------------------------------------------------------------

static void pm_append_start_code(uint8_t *dst, size_t *pos) {
    dst[(*pos)++] = 0;
    dst[(*pos)++] = 0;
    dst[(*pos)++] = 0;
    dst[(*pos)++] = 1;
}

static int pm_read_nal_length(const uint8_t *data, size_t len, size_t pos, int length_size, uint32_t *out) {
    if (length_size < 1 || length_size > 4 || pos + (size_t)length_size > len) return 0;
    uint32_t value = 0;
    for (int i = 0; i < length_size; i++) {
        value = (value << 8) | data[pos + (size_t)i];
    }
    *out = value;
    return 1;
}

/// Convert one AVCC access unit to Annex-B, prepending SPS/PPS on keyframes.
static uint8_t *pm_vt_to_annexb(CMSampleBufferRef sample, int is_key, size_t *out_len) {
    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sample);
    CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sample);
    if (!fmt || !block) return NULL;
    size_t total_len = 0;
    if (CMBlockBufferGetDataLength(block, &total_len) != kCMBlockBufferNoErr || total_len == 0) {
        return NULL;
    }
    uint8_t *avcc = (uint8_t *)malloc(total_len);
    if (!avcc) return NULL;
    if (CMBlockBufferCopyDataBytes(block, 0, total_len, avcc) != kCMBlockBufferNoErr) {
        free(avcc);
        return NULL;
    }

    size_t sps_size = 0, pps_size = 0;
    const uint8_t *sps = NULL, *pps = NULL;
    size_t param_count = 0;
    int32_t nal_length_size = 4;
    if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 0, &sps, &sps_size, &param_count, &nal_length_size) != noErr) {
        sps = NULL;
        sps_size = 0;
    }
    if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, 1, &pps, &pps_size, &param_count, &nal_length_size) != noErr) {
        pps = NULL;
        pps_size = 0;
    }
    if (nal_length_size < 1 || nal_length_size > 4) nal_length_size = 4;

    size_t capacity = total_len * 4 + sps_size + pps_size + 64;
    uint8_t *out = (uint8_t *)malloc(capacity);
    if (!out) {
        free(avcc);
        return NULL;
    }
    size_t pos = 0;
    if (is_key) {
        if (sps && sps_size > 0) {
            pm_append_start_code(out, &pos);
            memcpy(out + pos, sps, sps_size);
            pos += sps_size;
        }
        if (pps && pps_size > 0) {
            pm_append_start_code(out, &pos);
            memcpy(out + pos, pps, pps_size);
            pos += pps_size;
        }
    }
    size_t cursor = 0;
    while (cursor < total_len) {
        uint32_t nal_len = 0;
        if (!pm_read_nal_length(avcc, total_len, cursor, nal_length_size, &nal_len)) break;
        cursor += (size_t)nal_length_size;
        if (nal_len == 0 || cursor + nal_len > total_len) break;
        pm_append_start_code(out, &pos);
        memcpy(out + pos, avcc + cursor, nal_len);
        pos += nal_len;
        cursor += nal_len;
    }
    free(avcc);
    if (pos == 0) {
        free(out);
        return NULL;
    }
    *out_len = pos;
    return out;
}

// ---------------------------------------------------------------------------
// Video capture
// ---------------------------------------------------------------------------

#define PM_VIDEO_RING_SLOTS 8

typedef struct {
    uint32_t seq;
    uint32_t width;
    uint32_t height;
    int keyframe;
    uint8_t *data;
    size_t len;
} PmVideoSlot;

@interface PmMacVideo : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    os_unfair_lock _lock;
    BOOL _active;
    uint32_t _seq;
    uint32_t _width;
    uint32_t _height;
    uint32_t _fps;
    uint32_t _bitrate;
    uint32_t _level_idc;
    SCStream *_stream;
    dispatch_queue_t _sampleQueue;
    VTCompressionSessionRef _session;
    CVPixelBufferRef _lastPixel;
    PmVideoSlot _slots[PM_VIDEO_RING_SLOTS];
    BOOL _forceKeyframe;
}
- (int)startWithDisplay:(uint32_t)displayId width:(uint32_t)width height:(uint32_t)height fps:(uint32_t)fps bitrate:(uint32_t)bitrate levelIdc:(uint32_t)levelIdc;
- (void)stopCapture;
- (void)setBitrate:(uint32_t)bitrate;
- (void)requestKeyframe;
- (void)encodePixelBuffer:(CVPixelBufferRef)pixel pts:(CMTime)pts force:(BOOL)force;
@end

static PmMacVideo *gVideo = nil;

static void pm_video_output_callback(void *refCon, void *sourceFrameRefCon, OSStatus status,
                                     VTEncodeInfoFlags infoFlags, CMSampleBufferRef sampleBuffer) {
    (void)sourceFrameRefCon;
    (void)infoFlags;
    if (status != noErr || !sampleBuffer) return;
    PmMacVideo *cap = (__bridge PmMacVideo *)refCon;
    if (!cap) return;

    os_unfair_lock_lock(&cap->_lock);
    BOOL active = cap->_active;
    os_unfair_lock_unlock(&cap->_lock);
    if (!active) return;

    CFArrayRef attachments = CMSampleBufferGetSampleAttachmentsArray(sampleBuffer, false);
    BOOL isKey = YES;
    if (attachments && CFArrayGetCount(attachments) > 0) {
        CFDictionaryRef attachment = (CFDictionaryRef)CFArrayGetValueAtIndex(attachments, 0);
        CFBooleanRef notSync = NULL;
        if (CFDictionaryGetValueIfPresent(attachment, kCMSampleAttachmentKey_NotSync, (const void **)&notSync)) {
            isKey = !CFBooleanGetValue(notSync);
        }
    }

    size_t len = 0;
    uint8_t *data = pm_vt_to_annexb(sampleBuffer, isKey ? 1 : 0, &len);
    if (!data || len == 0) {
        if (data) free(data);
        return;
    }

    os_unfair_lock_lock(&cap->_lock);
    if (cap->_active) {
        uint32_t seq = cap->_seq++;
        PmVideoSlot *slot = &cap->_slots[seq % PM_VIDEO_RING_SLOTS];
        if (slot->data) free(slot->data);
        slot->seq = seq;
        slot->width = cap->_width;
        slot->height = cap->_height;
        slot->keyframe = isKey ? 1 : 0;
        slot->data = data;
        slot->len = len;
        data = NULL;
    }
    os_unfair_lock_unlock(&cap->_lock);
    if (data) free(data);
}

static BOOL pm_profile_level_for_idc(uint32_t level_idc, CFStringRef *out) {
    if (level_idc > 0x2a) {
        *out = kVTProfileLevel_H264_Baseline_5_0;
    } else if (level_idc > 0x20) {
        *out = kVTProfileLevel_H264_Baseline_4_0;
    } else {
        *out = kVTProfileLevel_H264_Baseline_3_1;
    }
    return YES;
}

static int pm_create_vt_session(PmMacVideo *cap) {
    CFMutableDictionaryRef spec = CFDictionaryCreateMutable(kCFAllocatorDefault, 0,
                                                            &kCFTypeDictionaryKeyCallBacks,
                                                            &kCFTypeDictionaryValueCallBacks);
    OSStatus st = VTCompressionSessionCreate(kCFAllocatorDefault,
                                             (int32_t)cap->_width,
                                             (int32_t)cap->_height,
                                             kCMVideoCodecType_H264,
                                             spec,
                                             NULL,
                                             NULL,
                                             pm_video_output_callback,
                                             (__bridge void *)cap,
                                             &cap->_session);
    if (spec) CFRelease(spec);
    if (st != noErr || !cap->_session) {
        pm_set_error("VTCompressionSessionCreate failed (%d)", (int)st);
        return -2;
    }
    VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_RealTime, kCFBooleanTrue);
    VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_AllowFrameReordering, kCFBooleanFalse);
    CFStringRef profile = kVTProfileLevel_H264_Baseline_AutoLevel;
    pm_profile_level_for_idc(cap->_level_idc, &profile);
    VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_ProfileLevel, profile);
    VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_H264EntropyMode, kVTH264EntropyMode_CAVLC);

    int32_t fps = (int32_t)(cap->_fps > 0 ? cap->_fps : 30);
    CFNumberRef fpsNum = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &fps);
    if (fpsNum) {
        VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_ExpectedFrameRate, fpsNum);
        CFRelease(fpsNum);
    }
    int32_t bitrate = (int32_t)(cap->_bitrate > 100000 ? cap->_bitrate : 100000);
    CFNumberRef bitrateNum = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &bitrate);
    if (bitrateNum) {
        VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_AverageBitRate, bitrateNum);
        CFRelease(bitrateNum);
    }
    int32_t gop = fps * 2;
    CFNumberRef gopNum = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &gop);
    if (gopNum) {
        VTSessionSetProperty(cap->_session, kVTCompressionPropertyKey_MaxKeyFrameInterval, gopNum);
        CFRelease(gopNum);
    }
    if (VTCompressionSessionPrepareToEncodeFrames(cap->_session) != noErr) {
        VTCompressionSessionInvalidate(cap->_session);
        CFRelease(cap->_session);
        cap->_session = NULL;
        pm_set_error("VTCompressionSessionPrepareToEncodeFrames failed");
        return -2;
    }
    return 0;
}

@implementation PmMacVideo

- (instancetype)init {
    self = [super init];
    if (self) {
        _lock = OS_UNFAIR_LOCK_INIT;
        _sampleQueue = dispatch_queue_create("palmpad.mac.video", DISPATCH_QUEUE_SERIAL);
    }
    return self;
}

- (void)clearSlotsLocked {
    for (int i = 0; i < PM_VIDEO_RING_SLOTS; i++) {
        if (_slots[i].data) {
            free(_slots[i].data);
            _slots[i].data = NULL;
        }
        _slots[i].len = 0;
    }
}

- (void)encodePixelBuffer:(CVPixelBufferRef)pixel pts:(CMTime)pts force:(BOOL)force {
    VTCompressionSessionRef session = NULL;
    os_unfair_lock_lock(&_lock);
    if (_active && _session) {
        session = _session;
        CFRetain(session);
        if (pixel) CVPixelBufferRetain(pixel);
        if (_lastPixel) CVPixelBufferRelease(_lastPixel);
        _lastPixel = pixel;
        BOOL setForce = force || _forceKeyframe;
        if (setForce) _forceKeyframe = NO;
        os_unfair_lock_unlock(&_lock);
        CFMutableDictionaryRef props = NULL;
        if (setForce) {
            props = CFDictionaryCreateMutable(kCFAllocatorDefault, 1,
                                              &kCFTypeDictionaryKeyCallBacks,
                                              &kCFTypeDictionaryValueCallBacks);
            CFDictionarySetValue(props, kVTEncodeFrameOptionKey_ForceKeyFrame, kCFBooleanTrue);
        }
        if (pixel) {
            VTCompressionSessionEncodeFrame(session, pixel, pts, kCMTimeInvalid, props, NULL, NULL);
        }
        if (props) CFRelease(props);
        CFRelease(session);
    } else {
        os_unfair_lock_unlock(&_lock);
    }
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type != SCStreamOutputTypeScreen || !sampleBuffer) return;
    CVPixelBufferRef pixel = CMSampleBufferGetImageBuffer(sampleBuffer);
    if (!pixel) return;
    CMTime pts = CMSampleBufferGetPresentationTimeStamp(sampleBuffer);
    [self encodePixelBuffer:pixel pts:pts force:NO];
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    os_unfair_lock_lock(&_lock);
    _active = NO;
    os_unfair_lock_unlock(&_lock);
    if (error) {
        pm_set_error("ScreenCaptureKit stopped: %s", error.localizedDescription.UTF8String ?: "unknown error");
    }
}

- (int)startWithDisplay:(uint32_t)displayId width:(uint32_t)width height:(uint32_t)height fps:(uint32_t)fps bitrate:(uint32_t)bitrate levelIdc:(uint32_t)levelIdc {
    if (@available(macOS 12.3, *)) {
    } else {
        pm_set_error("ScreenCaptureKit requires macOS 12.3 or newer");
        return -6;
    }
    if (!CGPreflightScreenCaptureAccess()) {
        pm_set_error("screen recording permission is not granted");
        return -4;
    }
    if (width < 16 || height < 16 || (width & 1) || (height & 1)) {
        pm_set_error("invalid capture dimensions");
        return -1;
    }

    [self stopCapture];

    os_unfair_lock_lock(&_lock);
    _width = width;
    _height = height;
    _fps = fps;
    _bitrate = bitrate;
    _level_idc = levelIdc;
    _seq = 0;
    _forceKeyframe = YES;
    os_unfair_lock_unlock(&_lock);

    __block SCShareableContent *content = nil;
    __block NSError *contentError = nil;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *shareable, NSError *error) {
        content = shareable;
        contentError = error;
        dispatch_semaphore_signal(sem);
    }];
    if (dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        pm_set_error("timed out waiting for ScreenCaptureKit content");
        return -2;
    }
    if (!content || content.displays.count == 0) {
        pm_set_error("ScreenCaptureKit content unavailable: %s",
                     contentError.localizedDescription.UTF8String ?: "no displays");
        return -4;
    }
    SCDisplay *targetDisplay = content.displays.firstObject;
    if (displayId != 0) {
        for (SCDisplay *display in content.displays) {
            if ((uint32_t)display.displayID == displayId) {
                targetDisplay = display;
                break;
            }
        }
    }

    SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:targetDisplay excludingWindows:@[]];
    SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
    cfg.width = width;
    cfg.height = height;
    cfg.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
    cfg.colorSpaceName = kCGColorSpaceSRGB;
    cfg.colorMatrix = kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;
    cfg.showsCursor = NO;
    cfg.queueDepth = 3;
    cfg.minimumFrameInterval = CMTimeMake(1, (int32_t)(fps > 0 ? fps : 30));
    if (@available(macOS 13.0, *)) {
        cfg.capturesAudio = NO;
        cfg.excludesCurrentProcessAudio = YES;
    }

    if (pm_create_vt_session(self) != 0) {
        return -2;
    }

    SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:self];
    NSError *addError = nil;
    if (![stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:_sampleQueue error:&addError]) {
        pm_set_error("addStreamOutput failed: %s", addError.localizedDescription.UTF8String ?: "unknown error");
        VTCompressionSessionInvalidate(_session);
        CFRelease(_session);
        _session = NULL;
        return -2;
    }
    _stream = stream;
    os_unfair_lock_lock(&_lock);
    _active = YES;
    os_unfair_lock_unlock(&_lock);

    __block NSError *startError = nil;
    dispatch_semaphore_t startSem = dispatch_semaphore_create(0);
    [stream startCaptureWithCompletionHandler:^(NSError *error) {
        startError = error;
        dispatch_semaphore_signal(startSem);
    }];
    if (dispatch_semaphore_wait(startSem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        pm_set_error("timed out starting ScreenCaptureKit stream");
        [self stopCapture];
        return -2;
    }
    if (startError) {
        pm_set_error("ScreenCaptureKit start failed: %s", startError.localizedDescription.UTF8String ?: "unknown error");
        int code = (startError.code == -3801) ? -4 : -2;
        [self stopCapture];
        return code;
    }
    return 0;
}

- (void)stopCapture {
    os_unfair_lock_lock(&_lock);
    BOOL wasActive = _active;
    _active = NO;
    SCStream *stream = _stream;
    _stream = nil;
    VTCompressionSessionRef session = _session;
    _session = NULL;
    CVPixelBufferRef last = _lastPixel;
    _lastPixel = NULL;
    if (!wasActive && !stream && !session) {
        [self clearSlotsLocked];
        os_unfair_lock_unlock(&_lock);
        return;
    }
    os_unfair_lock_unlock(&_lock);

    if (stream) {
        NSError *rmErr = nil;
        [stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:&rmErr];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [stream stopCaptureWithCompletionHandler:^(NSError *error) {
            (void)error;
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    }
    if (session) {
        VTCompressionSessionCompleteFrames(session, kCMTimeInvalid);
        VTCompressionSessionInvalidate(session);
        CFRelease(session);
    }
    if (last) CVPixelBufferRelease(last);
    os_unfair_lock_lock(&_lock);
    [self clearSlotsLocked];
    os_unfair_lock_unlock(&_lock);
}

- (void)setBitrate:(uint32_t)bitrate {
    os_unfair_lock_lock(&_lock);
    _bitrate = bitrate;
    VTCompressionSessionRef session = _session;
    if (session) CFRetain(session);
    os_unfair_lock_unlock(&_lock);
    if (session) {
        int32_t bps = (int32_t)(bitrate > 100000 ? bitrate : 100000);
        CFNumberRef num = CFNumberCreate(kCFAllocatorDefault, kCFNumberSInt32Type, &bps);
        if (num) {
            VTSessionSetProperty(session, kVTCompressionPropertyKey_AverageBitRate, num);
            CFRelease(num);
        }
        CFRelease(session);
    }
}

- (void)requestKeyframe {
    CVPixelBufferRef pixel = NULL;
    os_unfair_lock_lock(&_lock);
    _forceKeyframe = YES;
    if (_lastPixel) {
        pixel = _lastPixel;
        CVPixelBufferRetain(pixel);
    }
    os_unfair_lock_unlock(&_lock);
    if (pixel) {
        // Re-encode the most recent picture so a static desktop still answers
        // a PLI/FIR request without waiting for the next screen change.
        CMTime now = CMClockGetTime(CMClockGetHostTimeClock());
        [self encodePixelBuffer:pixel pts:now force:YES];
        CVPixelBufferRelease(pixel);
    }
}

- (void)dealloc {
    [self stopCapture];
    [self clearSlotsLocked];
}

@end

int pm_mac_video_start(uint32_t display_id, uint32_t width, uint32_t height, uint32_t fps,
                       uint32_t bitrate_bps, uint32_t level_idc) {
    if (gVideo == nil) {
        gVideo = [[PmMacVideo alloc] init];
    }
    return [gVideo startWithDisplay:display_id width:width height:height fps:fps bitrate:bitrate_bps levelIdc:level_idc];
}

void pm_mac_video_stop(void) {
    if (gVideo) [gVideo stopCapture];
}

int pm_mac_video_is_active(void) {
    if (!gVideo) return 0;
    os_unfair_lock_lock(&gVideo->_lock);
    BOOL active = gVideo->_active;
    os_unfair_lock_unlock(&gVideo->_lock);
    return active ? 1 : 0;
}

int pm_mac_video_take_frame(uint32_t after_seq, uint32_t *out_w, uint32_t *out_h,
                            uint32_t *out_seq, int *out_key, uint8_t **out_data,
                            size_t *out_len) {
    if (!gVideo || !out_data || !out_len) return 0;
    os_unfair_lock_lock(&gVideo->_lock);
    PmVideoSlot *best = NULL;
    uint32_t best_seq = 0;
    for (int i = 0; i < PM_VIDEO_RING_SLOTS; i++) {
        PmVideoSlot *slot = &gVideo->_slots[i];
        if (slot->data && (int32_t)(slot->seq - after_seq) > 0) {
            if (!best || (int32_t)(slot->seq - best_seq) > 0) {
                best = slot;
                best_seq = slot->seq;
            }
        }
    }
    int found = 0;
    if (best && best->len > 0) {
        uint8_t *copy = (uint8_t *)malloc(best->len);
        if (copy) {
            memcpy(copy, best->data, best->len);
            *out_w = best->width;
            *out_h = best->height;
            *out_seq = best->seq;
            *out_key = best->keyframe;
            *out_data = copy;
            *out_len = best->len;
            found = 1;
        }
    }
    os_unfair_lock_unlock(&gVideo->_lock);
    return found;
}

void pm_mac_free(void *ptr) {
    if (ptr) free(ptr);
}

void pm_mac_video_set_bitrate(uint32_t bitrate_bps) {
    if (gVideo) [gVideo setBitrate:bitrate_bps];
}

void pm_mac_video_request_keyframe(void) {
    if (gVideo) [gVideo requestKeyframe];
}

// ---------------------------------------------------------------------------
// System audio capture (dedicated ScreenCaptureKit stream)
// ---------------------------------------------------------------------------

#define PM_AUDIO_RING_CAPACITY 12000  // 250 ms at 48 kHz mono

@interface PmMacAudio : NSObject <SCStreamOutput, SCStreamDelegate> {
@public
    pthread_mutex_t _ringLock;
    int16_t _ring[PM_AUDIO_RING_CAPACITY];
    size_t _ringHead;
    size_t _ringCount;
    uint32_t _targetRate;
    double _phase;
    float _prevSample;
    BOOL _hasPrev;
    double _lastSrcRate;
    SCStream *_stream;
    dispatch_queue_t _queue;
    _Atomic(BOOL) _running;
}
- (int)startWithTargetRate:(uint32_t)targetRate;
- (void)stopCapture;
- (size_t)popInto:(int16_t *)out maxSamples:(size_t)maxSamples;
- (BOOL)isRunning;
@end

static void pm_audio_push_samples(PmMacAudio *cap, const float *samples, size_t count) {
    if (!cap || count == 0) return;
    pthread_mutex_lock(&cap->_ringLock);
    for (size_t i = 0; i < count; i++) {
        float value = samples[i];
        if (value < -1.0f) value = -1.0f;
        if (value > 1.0f) value = 1.0f;
        int16_t pcm = (int16_t)(value * 32767.0f);
        if (cap->_ringCount == PM_AUDIO_RING_CAPACITY) {
            cap->_ringHead = (cap->_ringHead + 1) % PM_AUDIO_RING_CAPACITY;
            cap->_ringCount--;
        }
        size_t tail = (cap->_ringHead + cap->_ringCount) % PM_AUDIO_RING_CAPACITY;
        cap->_ring[tail] = pcm;
        cap->_ringCount++;
    }
    pthread_mutex_unlock(&cap->_ringLock);
}

static inline float pm_audio_read_sample(const AudioBufferList *abl,
                                         const AudioStreamBasicDescription *asbd,
                                         UInt32 frame, UInt32 channel) {
    UInt32 bits = asbd->mBitsPerChannel;
    if (bits == 0) return 0.0f;
    UInt32 bytes = bits / 8;
    BOOL nonInterleaved = (asbd->mFormatFlags & kAudioFormatFlagIsNonInterleaved) != 0;
    BOOL isFloat = (asbd->mFormatFlags & kAudioFormatFlagIsFloat) != 0;
    const uint8_t *ptr = NULL;
    if (nonInterleaved) {
        if (channel >= abl->mNumberBuffers) return 0.0f;
        if (!abl->mBuffers[channel].mData) return 0.0f;
        ptr = (const uint8_t *)abl->mBuffers[channel].mData + (size_t)frame * bytes;
        if ((size_t)(frame + 1) * bytes > abl->mBuffers[channel].mDataByteSize) return 0.0f;
    } else {
        if (!abl->mBuffers[0].mData) return 0.0f;
        size_t offset = ((size_t)frame * asbd->mChannelsPerFrame + channel) * bytes;
        if (offset + bytes > abl->mBuffers[0].mDataByteSize) return 0.0f;
        ptr = (const uint8_t *)abl->mBuffers[0].mData + offset;
    }
    if (isFloat && bytes == 4) {
        float v = 0.0f;
        memcpy(&v, ptr, sizeof(v));
        return v;
    }
    if (isFloat && bytes == 8) {
        double v = 0.0;
        memcpy(&v, ptr, sizeof(v));
        return (float)v;
    }
    if (!isFloat && bytes == 2) {
        int16_t v = 0;
        memcpy(&v, ptr, sizeof(v));
        return (float)v / 32768.0f;
    }
    if (!isFloat && bytes == 4) {
        int32_t v = 0;
        memcpy(&v, ptr, sizeof(v));
        return (float)((double)v / 2147483648.0);
    }
    return 0.0f;
}

static void pm_audio_handle_sample_buffer(PmMacAudio *cap, CMSampleBufferRef sample) {
    if (!cap || !sample) return;
    CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sample);
    if (!fmt) return;
    const AudioStreamBasicDescription *asbd = CMAudioFormatDescriptionGetStreamBasicDescription(fmt);
    if (!asbd || asbd->mChannelsPerFrame == 0 || asbd->mSampleRate <= 0.0) return;
    CMItemCount numFrames = CMSampleBufferGetNumSamples(sample);
    if (numFrames <= 0) return;

    size_t needed = 0;
    OSStatus sizeSt = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sample, &needed, NULL, 0, NULL, NULL, 0, NULL);
    if (sizeSt != noErr || needed < sizeof(AudioBufferList) || needed > 65536) return;
    AudioBufferList *abl = (AudioBufferList *)calloc(1, needed);
    if (!abl) return;
    CMBlockBufferRef block = NULL;
    OSStatus st = CMSampleBufferGetAudioBufferListWithRetainedBlockBuffer(
        sample, NULL, abl, needed, NULL, NULL, 0, &block);
    if (st != noErr || abl->mNumberBuffers == 0) {
        if (block) CFRelease(block);
        free(abl);
        return;
    }

    double srcRate = asbd->mSampleRate;
    if (srcRate < 8000.0 || srcRate > 384000.0) srcRate = 48000.0;
    double targetRate = (double)(cap->_targetRate > 0 ? cap->_targetRate : 48000);
    if (fabs(srcRate - cap->_lastSrcRate) > 1.0) {
        cap->_lastSrcRate = srcRate;
        cap->_hasPrev = NO;
        cap->_phase = 0.0;
    }
    double step = srcRate / targetRate;
    UInt32 channels = asbd->mChannelsPerFrame;
    size_t maxOut = (size_t)((double)numFrames / (step > 0.01 ? step : 0.01) + 16);
    int16_t *out = (int16_t *)malloc(maxOut * sizeof(int16_t));
    if (!out) {
        if (block) CFRelease(block);
        free(abl);
        return;
    }
    size_t outCount = 0;
    for (CMItemCount i = 0; i < numFrames; i++) {
        float sum = 0.0f;
        for (UInt32 ch = 0; ch < channels; ch++) {
            sum += pm_audio_read_sample(abl, asbd, (UInt32)i, ch);
        }
        float current = sum / (float)channels;
        if (!cap->_hasPrev) {
            cap->_prevSample = current;
            cap->_hasPrev = YES;
            cap->_phase = 0.0;
            continue;
        }
        while (cap->_phase < 1.0 && outCount < maxOut) {
            float v = cap->_prevSample + (current - cap->_prevSample) * (float)cap->_phase;
            if (v < -1.0f) v = -1.0f;
            if (v > 1.0f) v = 1.0f;
            out[outCount++] = (int16_t)(v * 32767.0f);
            cap->_phase += step;
        }
        cap->_phase -= 1.0;
        cap->_prevSample = current;
    }
    pthread_mutex_lock(&cap->_ringLock);
    for (size_t i = 0; i < outCount; i++) {
        if (cap->_ringCount == PM_AUDIO_RING_CAPACITY) {
            cap->_ringHead = (cap->_ringHead + 1) % PM_AUDIO_RING_CAPACITY;
            cap->_ringCount--;
        }
        size_t tail = (cap->_ringHead + cap->_ringCount) % PM_AUDIO_RING_CAPACITY;
        cap->_ring[tail] = out[i];
        cap->_ringCount++;
    }
    pthread_mutex_unlock(&cap->_ringLock);
    free(out);
    if (block) CFRelease(block);
    free(abl);
}

@implementation PmMacAudio

- (instancetype)init {
    self = [super init];
    if (self) {
        pthread_mutex_init(&_ringLock, NULL);
        _queue = dispatch_queue_create("palmpad.mac.audio", DISPATCH_QUEUE_SERIAL);
        _targetRate = 48000;
    }
    return self;
}

- (void)stream:(SCStream *)stream didOutputSampleBuffer:(CMSampleBufferRef)sampleBuffer ofType:(SCStreamOutputType)type {
    (void)stream;
    if (type == SCStreamOutputTypeAudio && sampleBuffer) {
        pm_audio_handle_sample_buffer(self, sampleBuffer);
    }
}

- (void)stream:(SCStream *)stream didStopWithError:(NSError *)error {
    (void)stream;
    atomic_store(&_running, NO);
    if (error) {
        pm_set_error("ScreenCaptureKit audio stopped: %s", error.localizedDescription.UTF8String ?: "unknown error");
    }
}

- (int)startWithTargetRate:(uint32_t)targetRate {
    if (@available(macOS 13.0, *)) {
    } else {
        pm_set_error("ScreenCaptureKit system audio requires macOS 13 or newer");
        return -6;
    }
    if (!CGPreflightScreenCaptureAccess()) {
        pm_set_error("screen recording permission is not granted");
        return -4;
    }
    _targetRate = targetRate > 0 ? targetRate : 48000;

    __block SCShareableContent *content = nil;
    __block NSError *contentError = nil;
    dispatch_semaphore_t sem = dispatch_semaphore_create(0);
    [SCShareableContent getShareableContentWithCompletionHandler:^(SCShareableContent *shareable, NSError *error) {
        content = shareable;
        contentError = error;
        dispatch_semaphore_signal(sem);
    }];
    if (dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        pm_set_error("timed out waiting for ScreenCaptureKit audio content");
        return -2;
    }
    if (!content || content.displays.count == 0) {
        pm_set_error("ScreenCaptureKit audio content unavailable: %s",
                     contentError.localizedDescription.UTF8String ?: "no displays");
        return -2;
    }
    SCDisplay *display = content.displays.firstObject;
    SCContentFilter *filter = [[SCContentFilter alloc] initWithDisplay:display excludingWindows:@[]];
    SCStreamConfiguration *cfg = [[SCStreamConfiguration alloc] init];
    cfg.width = 2;
    cfg.height = 2;
    cfg.pixelFormat = kCVPixelFormatType_32BGRA;
    cfg.minimumFrameInterval = CMTimeMake(1, 1);
    cfg.queueDepth = 3;
    cfg.showsCursor = NO;
    if (@available(macOS 13.0, *)) {
        cfg.capturesAudio = YES;
        cfg.sampleRate = 48000;
        cfg.channelCount = 2;
        cfg.excludesCurrentProcessAudio = YES;
    }

    SCStream *stream = [[SCStream alloc] initWithFilter:filter configuration:cfg delegate:self];
    NSError *addError = nil;
    if (![stream addStreamOutput:self type:SCStreamOutputTypeAudio sampleHandlerQueue:_queue error:&addError]) {
        pm_set_error("audio addStreamOutput failed: %s", addError.localizedDescription.UTF8String ?: "unknown error");
        return -2;
    }
    // ScreenCaptureKit expects a screen sink alongside the audio output on
    // some OS versions; keep a minimal no-op screen callback.
    [stream addStreamOutput:self type:SCStreamOutputTypeScreen sampleHandlerQueue:_queue error:&addError];

    __block NSError *startError = nil;
    dispatch_semaphore_t startSem = dispatch_semaphore_create(0);
    [stream startCaptureWithCompletionHandler:^(NSError *error) {
        startError = error;
        dispatch_semaphore_signal(startSem);
    }];
    if (dispatch_semaphore_wait(startSem, dispatch_time(DISPATCH_TIME_NOW, 10 * NSEC_PER_SEC)) != 0) {
        pm_set_error("timed out starting ScreenCaptureKit audio stream");
        return -2;
    }
    if (startError) {
        pm_set_error("ScreenCaptureKit audio start failed: %s", startError.localizedDescription.UTF8String ?: "unknown error");
        int code = (startError.code == -3801) ? -4 : -2;
        return code;
    }
    _stream = stream;
    atomic_store(&_running, YES);
    return 0;
}

- (void)stopCapture {
    atomic_store(&_running, NO);
    SCStream *stream = _stream;
    _stream = nil;
    if (stream) {
        NSError *rmErr = nil;
        [stream removeStreamOutput:self type:SCStreamOutputTypeAudio error:&rmErr];
        [stream removeStreamOutput:self type:SCStreamOutputTypeScreen error:&rmErr];
        dispatch_semaphore_t sem = dispatch_semaphore_create(0);
        [stream stopCaptureWithCompletionHandler:^(NSError *error) {
            (void)error;
            dispatch_semaphore_signal(sem);
        }];
        dispatch_semaphore_wait(sem, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC));
    }
}

- (size_t)popInto:(int16_t *)out maxSamples:(size_t)maxSamples {
    if (!out || maxSamples == 0) return 0;
    pthread_mutex_lock(&_ringLock);
    size_t count = _ringCount < maxSamples ? _ringCount : maxSamples;
    for (size_t i = 0; i < count; i++) {
        out[i] = _ring[(_ringHead + i) % PM_AUDIO_RING_CAPACITY];
    }
    _ringHead = (_ringHead + count) % PM_AUDIO_RING_CAPACITY;
    _ringCount -= count;
    pthread_mutex_unlock(&_ringLock);
    return count;
}

- (BOOL)isRunning {
    return atomic_load(&_running) ? YES : NO;
}

- (void)dealloc {
    [self stopCapture];
    pthread_mutex_destroy(&_ringLock);
}

@end

int pm_mac_audio_available(void) {
    if (@available(macOS 13.0, *)) {
        return 1;
    }
    return 0;
}

int pm_mac_audio_start(uint32_t target_rate, void **out_handle) {
    if (out_handle) *out_handle = NULL;
    PmMacAudio *audio = [[PmMacAudio alloc] init];
    int result = [audio startWithTargetRate:target_rate];
    if (result != 0) {
        return result;
    }
    if (out_handle) {
        *out_handle = (__bridge_retained void *)audio;
    }
    return 0;
}

void pm_mac_audio_stop(void *handle) {
    if (!handle) return;
    PmMacAudio *audio = (__bridge_transfer PmMacAudio *)handle;
    [audio stopCapture];
}

size_t pm_mac_audio_pop(void *handle, int16_t *out, size_t max_samples) {
    if (!handle) return 0;
    PmMacAudio *audio = (__bridge PmMacAudio *)handle;
    return [audio popInto:out maxSamples:max_samples];
}

int pm_mac_audio_is_running(void *handle) {
    if (!handle) return 0;
    PmMacAudio *audio = (__bridge PmMacAudio *)handle;
    return [audio isRunning] ? 1 : 0;
}
