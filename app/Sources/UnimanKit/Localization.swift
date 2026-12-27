import Foundation

let resources = resourceBundle()

/// The strings bundle, from the app's Contents/Resources if it is there.
/// Some SwiftPM versions make `Bundle.module` look only next to the executable
/// and in the .build folder, so an app without .build would crash. The bundle
/// stays in Contents/Resources because codesign rejects it in the app's root.
func resourceBundle(in resourceURL: URL? = Bundle.main.resourceURL) -> Bundle {
    if let url = resourceURL?.appendingPathComponent("UnimanApp_UnimanKit.bundle"),
       let bundle = Bundle(url: url) {
        return bundle
    }
    return Bundle.module
}

func localized(_ key: String.LocalizationValue) -> String {
    String(localized: key, bundle: resources)
}
