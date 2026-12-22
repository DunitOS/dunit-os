#include <dunit.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

namespace {
constexpr char display_path[] = "/tmp/p4-typed-transfer/café #.bin";
constexpr char uri[] = "file:///tmp/p4-typed-transfer/caf%C3%A9%20%23.bin\r\n";
constexpr uint8_t original[] = {'\0', 'D', 'u', 'n', 'i', 't', ' ', 'f', 'i', 'x', 't', 'u', 'r', 'e',
                                '\r', '\n', 0xff, 0x17, '\0'};
#define SPAN(s) reinterpret_cast<const uint8_t*>(s), sizeof(s) - 1

enum class Stage { Uri, Cancel, File, Reply };
struct State {
    Stage stage = Stage::Uri;
    uint64_t read = 0, incoming = 0, token = 0, publication = 0;
    bool data = false, published = false;
};

int build(void*, DunitUiNodeV1* nodes, uint32_t capacity) {
    if (!capacity) return -DUNIT_ENOBUFS;
    nodes[0] = DunitUiNodeV1{DUNIT_UI_TEXT, DUNIT_UI_ROOT, SPAN("endpoint"),
                         SPAN("C++ file endpoint: F6 read next stage, F5 republish, F9 exit"), 0};
    return 1;
}
int update(void*, uint64_t) { return 0; }

bool bytes(const uint8_t* actual, size_t length, const void* expected, size_t expected_length) {
    return length == expected_length && (!length || (actual && !memcmp(actual, expected, length)));
}

int conclude(void* session, uint64_t id, uint32_t status) {
    DunitTransferRequestV1 request{};
    DunitTransferResultV1 result{};
    request.kind = DUNIT_TRANSFER_KIND_COMPLETE;
    request.transfer = id;
    request.flags = status;
    return dunit_transfer_request_v1(session, &request, &result);
}

int close_and_check(void* session, uint64_t token) {
    DunitTransferRequestV1 request{};
    DunitTransferResultV1 result{};
    request.kind = DUNIT_C_FILE_CLOSE;
    request.capability = token;
    if (const int error = dunit_transfer_request_v1(session, &request, &result)) return error;
    uint8_t sentinel = 0x72;
    request.kind = DUNIT_C_FILE_READ;
    request.buffer = &sentinel;
    request.buffer_len = 1;
    return dunit_transfer_request_v1(session, &request, &result) == -DUNIT_EBADF && sentinel == 0x72
        ? 0 : -DUNIT_EIO;
}

int offer(void* session, uint64_t token, uint32_t action, DunitTransferResultV1& result) {
    DunitTransferRequestV1 request{};
    request.kind = DUNIT_TRANSFER_KIND_CLIPBOARD_OFFER;
    request.flags = request.preferred = action;
    request.files = &token;
    request.files_len = 1;
    return dunit_transfer_request_v1(session, &request, &result);
}

int callback(void* ptr, void* session, const DunitTransferEventV1* event) {
    auto& state = *static_cast<State*>(ptr);
    DunitTransferRequestV1 request{};
    DunitTransferResultV1 result{};
    if (event->input && event->input->kind == DUNIT_GUI_IN_KEY) {
        if (event->input->x == 0x40 && !state.read && state.stage != Stage::Reply) {
            const DunitTransferFormatV1 format = state.stage == Stage::Uri
                ? DunitTransferFormatV1{SPAN(DUNIT_TRANSFER_URI_LIST_MIME)}
                : DunitTransferFormatV1{SPAN(DUNIT_TRANSFER_FILES_MIME)};
            request.kind = DUNIT_TRANSFER_KIND_CLIPBOARD_READ;
            request.flags = request.preferred = DUNIT_TRANSFER_ACTION_COPY;
            request.formats = &format;
            request.formats_len = 1;
            if (const int error = dunit_transfer_request_v1(session, &request, &result)) return error;
            state.read = result.request;
            if (!state.read) return -DUNIT_EIO;
        } else if (event->input->x == 0x3f && state.stage == Stage::Reply && state.token && !state.publication) {
            if (const int error = offer(session, state.token, DUNIT_TRANSFER_ACTION_COPY, result)) return error;
            state.publication = result.request;
            if (!state.publication) return -DUNIT_EIO;
            if (const int error = close_and_check(session, state.token)) return error;
            state.token = 0;
        } else if (event->input->x == 0x43) {
            return state.published && !state.token && !state.read ? 1 : -DUNIT_EIO;
        }
    }

    if (state.read && event->request == state.read) {
        switch (event->kind) {
        case DUNIT_TRANSFER_KIND_OFFER:
            if (state.incoming || !event->transfer) return -DUNIT_EIO;
            state.incoming = event->transfer;
            break;
        case DUNIT_TRANSFER_KIND_DATA: {
            if (state.data || !state.incoming || event->transfer != state.incoming
                || event->representations_len != 1) return -DUNIT_EIO;
            state.data = true;
            const auto& rep = event->representations[0];
            if (state.stage == Stage::Uri) {
                if (event->files_len || !bytes(rep.mime, rep.mime_len, DUNIT_TRANSFER_URI_LIST_MIME,
                    sizeof(DUNIT_TRANSFER_URI_LIST_MIME) - 1) || !bytes(rep.data, rep.data_len, uri, sizeof(uri) - 1))
                    return -DUNIT_EIO;
                return conclude(session, event->transfer, DUNIT_TRANSFER_STATUS_OK);
            }
            if (!bytes(rep.mime, rep.mime_len, DUNIT_TRANSFER_FILES_MIME, sizeof(DUNIT_TRANSFER_FILES_MIME) - 1)
                || rep.data_len || event->files_len != 1) return -DUNIT_EIO;
            const auto& file = event->files[0];
            if (!file.capability || file.kind != DUNIT_TRANSFER_FILE_KIND_FILE
                || file.rights != (DUNIT_RIGHT_READ | DUNIT_RIGHT_TRANSFER)
                || !bytes(file.path, file.path_len, display_path, sizeof(display_path) - 1)) return -DUNIT_EIO;
            if (state.stage == Stage::Cancel) {
                if (const int error = close_and_check(session, file.capability)) return error;
                return conclude(session, event->transfer, DUNIT_TRANSFER_STATUS_CANCELLED);
            }
            if (state.stage != Stage::File || state.token) return -DUNIT_EIO;
            request.kind = DUNIT_C_FILE_STAT;
            request.capability = file.capability;
            if (const int error = dunit_transfer_request_v1(session, &request, &result)) return error;
            if (result.size != sizeof(original) || result.kind != DUNIT_TRANSFER_FILE_KIND_FILE ||
                result.rights != (DUNIT_RIGHT_READ | DUNIT_RIGHT_TRANSFER)) return -DUNIT_EIO;
            uint8_t content[sizeof(original)]{};
            request.kind = DUNIT_C_FILE_READ;
            request.buffer = content;
            request.buffer_len = sizeof(content);
            if (const int error = dunit_transfer_request_v1(session, &request, &result)) return error;
            if (result.size != sizeof(content) || memcmp(content, original, sizeof(content))) return -DUNIT_EIO;
            if (offer(session, file.capability, DUNIT_TRANSFER_ACTION_MOVE, result) != -DUNIT_EACCES) return -DUNIT_EIO;
            state.token = file.capability; // retain the token, never the borrowed file/view pointer
            return conclude(session, event->transfer, DUNIT_TRANSFER_STATUS_OK);
        }
        case DUNIT_TRANSFER_KIND_FINISHED:
            if (!state.data || event->transfer != state.incoming || event->arg0 !=
                (state.stage == Stage::Cancel ? DUNIT_TRANSFER_STATUS_CANCELLED : DUNIT_TRANSFER_STATUS_OK)) {
                return -DUNIT_EIO;
            }
            state.read = state.incoming = 0;
            state.data = false;
            if (state.stage == Stage::Uri) {
                state.stage = Stage::Cancel;
                puts("[P4TYPED] C++ exact URI bytes, no file grant");
            } else if (state.stage == Stage::Cancel) {
                state.stage = Stage::File;
                puts("[P4TYPED] C++ read finished Cancelled and explicitly closed token rejects read");
            } else {
                state.stage = Stage::Reply;
                puts("[P4TYPED] C++ read original inode bytes; read-only grant cannot offer move");
            }
            break;
        case DUNIT_TRANSFER_KIND_RESULT:
            if (event->arg0 != DUNIT_TRANSFER_STATUS_OK) return -DUNIT_EIO;
            break;
        default: break;
        }
    }
    if (state.publication && event->request == state.publication
        && event->kind == DUNIT_TRANSFER_KIND_RESULT && event->source) {
        if (event->arg0 != DUNIT_TRANSFER_STATUS_OK || state.published) return -DUNIT_EIO;
        state.published = true;
        puts("[P4TYPED] C++ granted copy durable after explicit token close");
    }
    return 0;
}
} // namespace

int main(int argc, char** argv, char** envp) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    State state;
    const DunitUiCallbacksV1 callbacks{DUNIT_UI_ABI_VERSION, sizeof(callbacks), &state, build, update};
    const DunitTransfersV1 transfers{DUNIT_UI_ABI_VERSION, sizeof(transfers), callback};
    const DunitUiExtendedV1 extended{DUNIT_UI_ABI_VERSION, sizeof(extended), nullptr, nullptr, &transfers};
    puts("[P4TYPED] C++ ready");
    const int result = dunit_ui_run_extended_v1(argc, argv, envp, 430, 175, &callbacks, &extended);
    if (result) printf("[P4TYPED] FAIL C++ error %d\n", result);
    return result ? 2 : 0;
}
