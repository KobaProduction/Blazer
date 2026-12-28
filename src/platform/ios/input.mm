#import <UIKit/UIKit.h>
#import <PhotosUI/PhotosUI.h>
#import <UniformTypeIdentifiers/UniformTypeIdentifiers.h>
#import "../apple/import.h"

extern "C" {
void blazer_keyboard_height(float height);
void blazer_install_window(void (*attach)(void *));
void blazer_open_url(BlazerBytes url);
void blazer_paste_text(BlazerBytes bytes);
void blazer_paste_image(BlazerBytes rgba, size_t width, size_t height);
}

namespace {
__weak UIWindow *hostWindow;
__weak UIWindowScene *hostScene;

UIWindow *window() {
    return hostWindow ?: hostScene.keyWindow;
}

void attachScene() {
    UIWindow *key = hostWindow;
    UIWindowScene *scene = hostScene;
    if (!key || !scene || key.windowScene == scene) return;
    key.windowScene = scene;
    key.frame = scene.coordinateSpace.bounds;
    [key makeKeyAndVisible];
}

void attachView(void *pointer) {
    UIView *view = (__bridge UIView *)pointer;
    hostWindow = view.window;
    attachScene();
}

void openLinks(NSSet<UIOpenURLContext *> *urls) {
    if (urls.count != 1) return;
    NSData *data = [urls.anyObject.URL.absoluteString dataUsingEncoding:NSUTF8StringEncoding];
    if (data.length && data.length <= 1024 * 1024) blazer_open_url(borrowed(data));
}

void updateKeyboard(NSNotification *event) {
    UIWindow *key = window();
    if (!key || [event.name isEqualToString:UIKeyboardWillHideNotification]) {
        return blazer_keyboard_height(0);
    }
    CGRect frame = [event.userInfo[UIKeyboardFrameEndUserInfoKey] CGRectValue];
    CGRect local = [key convertRect:frame fromCoordinateSpace:key.screen.coordinateSpace];
    CGRect overlap = CGRectIntersection(key.bounds, local);
    CGFloat height = CGRectIsNull(overlap) ? 0 : CGRectGetHeight(overlap);
    blazer_keyboard_height(static_cast<float>(height));
}

__attribute__((constructor)) void installKeyboard() {
    blazer_install_window(attachView);
    dispatch_async(dispatch_get_main_queue(), ^{
        NSNotificationCenter *center = NSNotificationCenter.defaultCenter;
        for (NSString *name in @[UIKeyboardWillChangeFrameNotification, UIKeyboardWillHideNotification]) {
            [center addObserverForName:name object:nil queue:NSOperationQueue.mainQueue
                            usingBlock:^(NSNotification *event) { updateKeyboard(event); }];
        }
    });
}

void pasteImage(UIImage *image) {
    CGImageRef source = image.CGImage;
    if (!source) return;
    size_t width = CGImageGetWidth(source), height = CGImageGetHeight(source);
    if (!width || !height || width > 4096 || height > 4096 || width * height > 8000000) return;
    NSMutableData *data = [NSMutableData dataWithLength:width * height * 4];
    CGColorSpaceRef space = CGColorSpaceCreateDeviceRGB();
    CGContextRef context = CGBitmapContextCreate(data.mutableBytes, width, height, 8, width * 4,
                                                space, kCGImageAlphaPremultipliedLast);
    CGColorSpaceRelease(space);
    if (!context) return;
    CGContextDrawImage(context, CGRectMake(0, 0, width, height), source);
    CGContextRelease(context);
    blazer_paste_image(borrowed(data), width, height);
}

void paste() {
    UIPasteboard *board = UIPasteboard.generalPasteboard;
    if (board.hasStrings) {
        NSData *bytes = [board.string dataUsingEncoding:NSUTF8StringEncoding];
        if (bytes.length) blazer_paste_text(borrowed(bytes));
    } else if (board.hasImages) {
        UIImage *image = board.image;
        dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
            @autoreleasepool { pasteImage(image); }
        });
    }
}
}

@interface BlazerSceneDelegate : UIResponder<UIWindowSceneDelegate>
@end

@implementation BlazerSceneDelegate
- (void)scene:(UIScene *)scene willConnectToSession:(UISceneSession *)session
      options:(UISceneConnectionOptions *)options {
    if (![scene isKindOfClass:UIWindowScene.class]) return;
    hostScene = (UIWindowScene *)scene;
    attachScene();
    openLinks(options.URLContexts);
}

- (void)scene:(UIScene *)scene openURLContexts:(NSSet<UIOpenURLContext *> *)contexts {
    openLinks(contexts);
}

- (void)sceneDidDisconnect:(UIScene *)scene {
    if (hostScene == scene) hostScene = nil;
}
@end

@interface BlazerImport : NSObject<UIDocumentPickerDelegate, PHPickerViewControllerDelegate,
                                   UIImagePickerControllerDelegate, UINavigationControllerDelegate>
@end

@implementation BlazerImport
- (void)documentPickerWasCancelled:(UIDocumentPickerViewController *)controller {
    blazer_import_reply('-', borrowed(nil));
}

- (void)documentPicker:(UIDocumentPickerViewController *)controller didPickDocumentsAtURLs:(NSArray<NSURL *> *)urls {
    if (!urls.firstObject) return blazer_import_reply('-', borrowed(nil));
    blazer::readDocument(urls.firstObject);
}

- (void)picker:(PHPickerViewController *)picker didFinishPicking:(NSArray<PHPickerResult *> *)results {
    [picker dismissViewControllerAnimated:YES completion:nil];
    NSItemProvider *provider = results.firstObject.itemProvider;
    if (!provider) return blazer_import_reply('-', borrowed(nil));
    [provider loadFileRepresentationForTypeIdentifier:UTTypeImage.identifier completionHandler:^(NSURL *file, NSError *error) {
        // The temporary URL is valid only for the lifetime of this callback.
        blazer::scanFile(file);
    }];
}

- (void)imagePickerControllerDidCancel:(UIImagePickerController *)picker {
    [picker dismissViewControllerAnimated:YES completion:nil];
    blazer_import_reply('-', borrowed(nil));
}

- (void)imagePickerController:(UIImagePickerController *)picker
     didFinishPickingMediaWithInfo:(NSDictionary<UIImagePickerControllerInfoKey, id> *)info {
    UIImage *image = info[UIImagePickerControllerOriginalImage];
    [picker dismissViewControllerAnimated:YES completion:nil];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
        @autoreleasepool { blazer::scanImage(image.CGImage); }
    });
}
@end

namespace blazer {
void presentImport(std::uint8_t kind, NSString *text) {
    if (kind == 'p') return paste();
    if (kind == 'w') {
        [UIPasteboard.generalPasteboard setItems:@[@{UTTypeUTF8PlainText.identifier: text}]
                                        options:@{UIPasteboardOptionLocalOnly: @YES}];
        return;
    }
    UIViewController *root = [window() rootViewController];
    if (!root || root.presentedViewController) return blazer_import_reply(kind, borrowed(nil));
    static BlazerImport *delegate = [BlazerImport new];
    UIViewController *sheet;
    if (kind == 'f') {
        UIDocumentPickerViewController *picker = [[UIDocumentPickerViewController alloc]
            initForOpeningContentTypes:@[UTTypeData] asCopy:NO];
        picker.delegate = delegate;
        sheet = picker;
    } else if (kind == 'q') {
        PHPickerConfiguration *config = [PHPickerConfiguration new];
        config.filter = PHPickerFilter.imagesFilter;
        config.selectionLimit = 1;
        PHPickerViewController *picker = [[PHPickerViewController alloc] initWithConfiguration:config];
        picker.delegate = delegate;
        sheet = picker;
    } else {
        if (![UIImagePickerController isSourceTypeAvailable:UIImagePickerControllerSourceTypeCamera]) {
            return blazer_import_reply('c', borrowed(nil));
        }
        UIImagePickerController *picker = [UIImagePickerController new];
        picker.sourceType = UIImagePickerControllerSourceTypeCamera;
        picker.delegate = delegate;
        sheet = picker;
    }
    sheet.modalPresentationStyle = UIModalPresentationFullScreen;
    [root presentViewController:sheet animated:YES completion:nil];
}
}
