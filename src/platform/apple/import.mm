#import <TargetConditionals.h>
#import <ImageIO/ImageIO.h>
#import <Vision/Vision.h>
#import "import.h"

#if TARGET_OS_OSX
#import <AppKit/AppKit.h>
#endif

namespace {
void dispatchImport(std::uint8_t kind, const std::uint8_t *bytes, size_t count) {
    @autoreleasepool {
        NSString *text = [[NSString alloc] initWithBytes:bytes length:count encoding:NSUTF8StringEncoding];
        if (!text) return;
        dispatch_async(dispatch_get_main_queue(), ^{
            blazer::presentImport(kind, text);
        });
    }
}

__attribute__((constructor)) void installImport() {
    blazer_install_import(dispatchImport);
}
}

namespace blazer {
void readDocument(NSURL *url) {
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool {
            const BOOL scoped = [url startAccessingSecurityScopedResource];
            NSFileCoordinator *coordinator = [[NSFileCoordinator alloc] initWithFilePresenter:nil];
            __block NSData *data = nil;
            [coordinator coordinateReadingItemAtURL:url options:0 error:nullptr byAccessor:^(NSURL *file) {
                NSNumber *regular = nil;
                if (![file getResourceValue:&regular forKey:NSURLIsRegularFileKey error:nullptr] || !regular.boolValue) return;
                NSFileHandle *handle = [NSFileHandle fileHandleForReadingFromURL:file error:nullptr];
                if (!handle) return;
                constexpr NSUInteger limit = 1024 * 1024 + 1;
                NSMutableData *buffer = [NSMutableData data];
                while (buffer.length < limit) {
                    NSData *chunk = [handle readDataUpToLength:limit - buffer.length error:nullptr];
                    if (!chunk || !chunk.length) {
                        if (chunk) data = buffer;
                        break;
                    }
                    [buffer appendData:chunk];
                }
                if (buffer.length == limit) data = buffer;
                [handle closeAndReturnError:nullptr];
            }];
            if (scoped) [url stopAccessingSecurityScopedResource];
            blazer_import_reply(data ? '+' : 'f', borrowed(data));
        }
    });
}

void scanImage(CGImageRef image) {
    if (!image) return blazer_import_reply('q', borrowed(nil));
    VNDetectBarcodesRequest *request = [VNDetectBarcodesRequest new];
    request.symbologies = @[VNBarcodeSymbologyQR];
    VNImageRequestHandler *handler = [[VNImageRequestHandler alloc] initWithCGImage:image options:@{}];
    if (![handler performRequests:@[request] error:nullptr]) return blazer_import_reply('q', borrowed(nil));
    if (request.results.count > 1) return blazer_import_reply('m', borrowed(nil));
    VNBarcodeObservation *code = request.results.firstObject;
    NSData *data = [code.payloadStringValue dataUsingEncoding:NSUTF8StringEncoding];
    blazer_import_reply(data.length ? '+' : 'n', borrowed(data));
}

void scanFile(NSURL *url) {
    @autoreleasepool {
        CGImageSourceRef source = url ? CGImageSourceCreateWithURL((__bridge CFURLRef)url, nullptr) : nullptr;
        if (!source) return blazer_import_reply('q', borrowed(nil));
        NSDictionary *options = @{
            (__bridge NSString *)kCGImageSourceCreateThumbnailFromImageAlways: @YES,
            (__bridge NSString *)kCGImageSourceCreateThumbnailWithTransform: @YES,
            (__bridge NSString *)kCGImageSourceThumbnailMaxPixelSize: @3072,
        };
        CGImageRef image = CGImageSourceCreateThumbnailAtIndex(source, 0, (__bridge CFDictionaryRef)options);
        CFRelease(source);
        scanImage(image);
        if (image) CGImageRelease(image);
    }
}

#if TARGET_OS_OSX
void presentImport(std::uint8_t kind, NSString *title) {
    NSOpenPanel *panel = [NSOpenPanel openPanel];
    panel.title = title;
    panel.allowsMultipleSelection = NO;
    panel.canChooseDirectories = NO;
    [panel beginWithCompletionHandler:^(NSModalResponse result) {
        NSURL *url = panel.URL;
        if (result != NSModalResponseOK || !url) return blazer_import_reply('-', borrowed(nil));
        if (kind == 'f') return readDocument(url);
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            scanFile(url);
        });
    }];
}
#endif
}
