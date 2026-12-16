// Stockage des secrets (jetons Plex, mots de passe Subsonic, clé d'API gregoarr) dans le
// Keychain iOS, pour le cœur Rust (protocole UniFFI `SecretStore`).
//
// Classe de protection « après le premier déverrouillage, cet appareil seulement » : la lecture
// continue écran verrouillé (le cœur peut relire un jeton en arrière-plan), et les secrets ne
// partent ni dans les sauvegardes iCloud ni vers un autre appareil.

import Foundation
import Security

final class KeychainStore: SecretStore, @unchecked Sendable {
    private let service = "com.jussetain.larsen"

    private func query(_ key: String) -> [String: Any] {
        [
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
            kSecAttrAccount as String: key,
        ]
    }

    func get(key: String) -> String? {
        var q = query(key)
        q[kSecReturnData as String] = true
        q[kSecMatchLimit as String] = kSecMatchLimitOne
        var out: CFTypeRef?
        guard SecItemCopyMatching(q as CFDictionary, &out) == errSecSuccess, let data = out as? Data else {
            return nil
        }
        return String(data: data, encoding: .utf8)
    }

    func set(key: String, value: String) -> Bool {
        let attrs: [String: Any] = [
            kSecValueData as String: Data(value.utf8),
            kSecAttrAccessible as String: kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
        ]
        let status = SecItemUpdate(query(key) as CFDictionary, attrs as CFDictionary)
        if status == errSecItemNotFound {
            var add = query(key)
            add.merge(attrs) { _, new in new }
            return SecItemAdd(add as CFDictionary, nil) == errSecSuccess
        }
        return status == errSecSuccess
    }

    func delete(key: String) {
        _ = SecItemDelete(query(key) as CFDictionary)
    }

    /// Efface tous les secrets de Larsen (installation neuve).
    func deleteAll() {
        _ = SecItemDelete([
            kSecClass as String: kSecClassGenericPassword,
            kSecAttrService as String: service,
        ] as CFDictionary)
    }
}
