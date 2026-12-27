// Offline adapter for the pinned SGMY sources. Only stdio is used here.
// Every wire primitive and all document operations are upstream functions.
#include "ass_attachment.h"
#include "ass_dialogue.h"
#include "ass_file.h"
#include "ass_info.h"
#include "ass_style.h"
#include "collab_state.h"
#include <libaegisub/cajun/reader.h>
#include <libaegisub/cajun/writer.h>
#include <libaegisub/collab/protocol.h>
#include <libaegisub/collab/permissions.h>
#include <iostream>
#include <sstream>
#include <stdexcept>

namespace {
using namespace agi::collab;
constexpr uint32_t host = 0x01020304;
constexpr uint32_t peer = 0x05060708;
constexpr uint32_t sequence = 0x10203040;

void require(bool ok, char const *message) {
    if (!ok) throw std::runtime_error(message);
}

std::string read_line() {
    std::string line;
    require(bool(std::getline(std::cin, line)), "missing test record");
    return line;
}

json::Object receive(Key256 const& key, uint32_t seq, uint8_t flags, char const *kind) {
    auto bytes = Base64UrlDecode(read_line());
    require(bytes.has_value(), "frame transport");
    auto header = ParseBinaryHeader(bytes->data(), bytes->size());
    require(header && header->flags == flags && header->from_peer_id == host &&
            header->to_peer_id == ((flags & kFlagBroadcast) ? 0 : peer) &&
            header->seq == seq && header->reserved == 0, "binary header");

    auto data = OpenPayload(key, bytes->data() + kBinaryHeaderSize, bytes->size() - kBinaryHeaderSize);
    require(data.has_value(), "open payload");
    if (flags & kFlagCompressed) {
        data = ZlibDecompress(data->data(), data->size());
        require(data.has_value(), "decompress");
    }
    std::istringstream input(std::string(data->begin(), data->end()));
    json::UnknownElement parsed;
    json::Reader::Read(parsed, input);
    auto& result = static_cast<json::Object&>(parsed);
    require(static_cast<json::String const&>(result.at("t")) == kind, "message type");
    return std::move(result);
}

// Same ordering and threshold as CollabController::SendAppMessage.
void send(Key256 const& key, uint32_t seq, bool broadcast, json::Object const& message) {
    std::ostringstream serialized;
    agi::JsonWriter::Write(message, serialized);
    auto text = serialized.str();
    std::vector<uint8_t> bytes(text.begin(), text.end());
    BinaryHeader h;
    h.flags = kFlagEncryptedE2E;
    if (broadcast) h.flags |= kFlagBroadcast | kFlagExcludeSelf;
    if (bytes.size() > 512) {
        auto shorter = ZlibCompress(bytes.data(), bytes.size());
        if (!shorter.empty() && shorter.size() < bytes.size()) {
            bytes.swap(shorter);
            h.flags |= kFlagCompressed;
        }
    }
    h.from_peer_id = peer;
    h.to_peer_id = broadcast ? 0 : host;
    h.seq = seq;
    auto encrypted = SealPayload(key, bytes.data(), bytes.size());
    auto frame = EncodeBinaryFrame(h, encrypted.data(), encrypted.size());
    std::cout << Base64UrlEncode(frame.data(), frame.size()) << '\n';
}

void exercise() {
    auto invite = read_line();
    auto key = UnwrapRoomKeyFromInvite(invite, "TEST-RUST", read_line());
    require(key.has_value(), "unwrap invite");
    const auto initial = receive(*key, sequence, kFlagCompressed | kFlagEncryptedE2E, "snapshot_full");
    const auto commit = receive(*key, sequence + 1,
        kFlagBroadcast | kFlagExcludeSelf | kFlagEncryptedE2E | kFlagCompressed, "op_commit");
    const auto chat = receive(*key, sequence + 2, kFlagEncryptedE2E, "chat");
    auto before = DeserializeShadow(static_cast<json::Object const&>(initial.at("doc")));
    auto ops = DeserializeOps(static_cast<json::Array const&>(commit.at("ops")));
    require(before.lines.size() == 2 && ops.size() == 7, "snapshot or op count");
    auto inverse = ComputeInverseOps(before, ops);

    AssFile document;
    SyncShadowState shadow;
    ApplyFullSnapshotToAssFile(document, shadow, before);
    ApplyOpsToAssFile(document, shadow, ops);
    auto after = CaptureShadow(document);
    auto digest = ComputeDocumentHash(after);
    require(digest == static_cast<json::String const&>(commit.at("hash")), "document hash");
    require(ComputeDocumentHash(shadow) == digest, "shadow vs document");

    json::Object snapshot;
    snapshot["t"] = "snapshot_full";
    snapshot["host_epoch"] = 1;
    snapshot["rev"] = 2;
    snapshot["project_name"] = "字幕测试.ass";
    snapshot["doc"] = SerializeShadow(after);
    json::Object undo;
    undo["t"] = "op_commit";
    undo["host_epoch"] = 1;
    undo["rev"] = 3;
    undo["author_id"] = int64_t(peer);
    undo["ops"] = SerializeOps(inverse);
    undo["hash"] = ComputeDocumentHash(before);
    ApplyOpsToAssFile(document, shadow, inverse);
    require(ComputeDocumentHash(CaptureShadow(document)) == ComputeDocumentHash(before), "undo");

    std::cout << WrapRoomKeyForInvite(invite, "test rust", *key) << '\n';
    send(*key, sequence, false, snapshot);
    send(*key, sequence + 1, true, undo);
    send(*key, sequence + 2, false, chat);

    json::Object room;
    room["t"] = "room_state";
    room["host_epoch"] = 1;
    room["frozen"] = false;
    room["link_enabled"] = true;
    room["approval_required"] = false;
    room["bulk_threshold"] = 50;
    json::Array members;
    for (auto role : {Role::Host, Role::CoHost, Role::Editor, Role::Timer,
                      Role::Translator, Role::Typesetter, Role::Viewer}) {
        json::Object member;
        member["peer_id"] = int64_t(role == Role::Host ? peer : role == Role::Editor ? host : 10 + members.size());
        member["nickname"] = RoleToString(role);
        member["role"] = RoleToString(role);
        member["perm_mask"] = int64_t(DefaultPermMaskForRole(role));
        member["is_host"] = role == Role::Host;
        member["pending"] = false;
        members.push_back(std::move(member));
    }
    room["members"] = std::move(members);
    json::Array locks;
    json::Object lock;
    lock["uid"] = std::to_string(before.line_order.at(0));
    lock["owner"] = int64_t(peer);
    locks.push_back(std::move(lock));
    room["locks"] = std::move(locks);
    send(*key, sequence + 3, true, room);

    // A repeated UID updates the existing row even if the anchor differs.
    SyncOp repeated;
    repeated.kind = SyncOpKind::LineInsert;
    repeated.uid = before.line_order.at(0);
    repeated.after_uid = before.line_order.at(1);
    repeated.line = before.lines.at(repeated.uid);
    repeated.line.margin = {7, 8, 9};
    repeated.line.actor = "美咲";
    repeated.line.text = "原位更新 " + std::string(640, 'x');
    ApplyOpsToAssFile(document, shadow, {repeated});
    auto replaced = CaptureShadow(document);
    require(replaced.line_order == before.line_order, "duplicate UID order");
    require(replaced.lines.at(repeated.uid) == repeated.line, "duplicate UID fields");
    json::Object update;
    update["t"] = "op_commit";
    update["host_epoch"] = 1;
    update["rev"] = 4;
    update["author_id"] = int64_t(peer);
    update["ops"] = SerializeOps({repeated});
    update["hash"] = ComputeDocumentHash(replaced);
    send(*key, sequence + 4, true, update);
}
}

int main() {
    try {
        exercise();
    } catch (const std::exception& error) {
        std::cerr << "C++ interoperability check failed: " << error.what() << '\n';
        return 1;
    }
}
