#pragma once

#import <Foundation/Foundation.h>
#import <CoreGraphics/CoreGraphics.h>
#include <cstdint>

// Matches safer-ffi's borrowed byte slice. The pointer must be nonnull,
// including for an empty slice. The receiver copies before returning.
struct BlazerBytes {
    const std::uint8_t *ptr;
    size_t len;
};

inline BlazerBytes borrowed(NSData *data) {
    static const std::uint8_t empty = 0;
    return {data.length ? static_cast<const std::uint8_t *>(data.bytes) : &empty, data.length};
}

extern "C" {
void blazer_install_import(void (*dispatch)(std::uint8_t, const std::uint8_t *, size_t));
void blazer_import_reply(std::uint8_t status, BlazerBytes bytes);
}

namespace blazer {
void presentImport(std::uint8_t kind, NSString *title);
void readDocument(NSURL *url);
void scanImage(CGImageRef image);
void scanFile(NSURL *url);
}
