import Foundation

let resources = Bundle.module

func localized(_ key: String.LocalizationValue) -> String {
    String(localized: key, bundle: resources)
}
