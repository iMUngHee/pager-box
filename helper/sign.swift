// Holds the one operation pager-box cannot do from Rust: signing with a Secure
// Enclave key that asks for the person at the keyboard every time.
//
//   pager-box-sign create <blob-file>
//   pager-box-sign public <blob-file>            uncompressed point on stdout, without asking
//   pager-box-sign sign <blob-file> <reason>     message on stdin, DER signature on stdout
//
// The blob is the key wrapped by this Mac's Secure Enclave. It is useless on
// another machine, and here every use still needs Touch ID or the password.
import CryptoKit
import Foundation
import LocalAuthentication
import Security

func fail(_ message: String, code: Int32 = 1) -> Never {
    FileHandle.standardError.write(Data((message + "\n").utf8))
    exit(code)
}

func create(blobPath: String) throws {
    var error: Unmanaged<CFError>?
    guard let access = SecAccessControlCreateWithFlags(
        nil, kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
        [.privateKeyUsage, .userPresence], &error)
    else { fail("access control: \(String(describing: error?.takeRetainedValue()))") }

    let signer = try SecureEnclave.P256.Signing.PrivateKey(accessControl: access)
    guard FileManager.default.createFile(
        atPath: blobPath, contents: signer.dataRepresentation,
        attributes: [.posixPermissions: 0o600])
    else { fail("cannot write \(blobPath)") }
}

// From the blob each time: a public key in a file of its own could be another one's.
func showPublic(blobPath: String) throws {
    let blob = try Data(contentsOf: URL(fileURLWithPath: blobPath))
    let signer = try SecureEnclave.P256.Signing.PrivateKey(dataRepresentation: blob)
    FileHandle.standardOutput.write(signer.publicKey.x963Representation)
}

func sign(blobPath: String, reason: String) throws {
    let blob = try Data(contentsOf: URL(fileURLWithPath: blobPath))
    let message = FileHandle.standardInput.readDataToEndOfFile()
    let context = LAContext()
    context.localizedReason = reason
    let signer = try SecureEnclave.P256.Signing.PrivateKey(
        dataRepresentation: blob, authenticationContext: context)
    FileHandle.standardOutput.write(try signer.signature(for: message).derRepresentation)
}

let args = Array(CommandLine.arguments.dropFirst())
do {
    switch (args.first, args.count) {
    case ("create", 2): try create(blobPath: args[1])
    case ("public", 2): try showPublic(blobPath: args[1])
    case ("sign", 3): try sign(blobPath: args[1], reason: args[2])
    default: fail("usage: pager-box-sign create <blob> | public <blob> | sign <blob> <reason>", code: 2)
    }
} catch {
    fail(error.localizedDescription)
}
