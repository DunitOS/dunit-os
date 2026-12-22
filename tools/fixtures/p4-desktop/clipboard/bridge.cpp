#include <dunit.h>
#include <stdint.h>
#include <stdio.h>
#include <string.h>

namespace {
constexpr char inbound[] = "native→C++: Привет 👩‍💻 e\u0301";
constexpr char outbound[] = "C++→native: こんにちは 🚀 a\u0301";
#define SPAN(s) reinterpret_cast<const uint8_t*>(s), sizeof(s) - 1

struct State {
    uint64_t read = 0;
    uint64_t received = 0;
    uint64_t published = 0;
    bool read_finished = false;
    bool publish_finished = false;
};

int build(void*, DunitUiNodeV1* nodes, uint32_t capacity) {
    if (!capacity) return -DUNIT_ENOBUFS;
    nodes[0] = DunitUiNodeV1{DUNIT_UI_TEXT, DUNIT_UI_ROOT, SPAN("endpoint"),
                            SPAN("C++20 clipboard endpoint: F6 read, F5 reply, F9 exit"), 0};
    return 1;
}
int update(void*, uint64_t) { return 0; }

int callback(void* ptr, void* session, const DunitTransferEventV1* event) {
    auto& state = *static_cast<State*>(ptr);
    DunitTransferRequestV1 request{};
    DunitTransferResultV1 result{};
    if (event->input && event->input->kind == DUNIT_GUI_IN_KEY) {
        if (event->input->x == 0x40 && !state.read) {
            const DunitTransferFormatV1 format{SPAN(DUNIT_TRANSFER_TEXT_MIME)};
            request.kind = DUNIT_TRANSFER_KIND_CLIPBOARD_READ;
            request.flags = request.preferred = DUNIT_TRANSFER_ACTION_COPY;
            request.formats = &format;
            request.formats_len = 1;
            const int error = dunit_transfer_request_v1(session, &request, &result);
            if (error) return error;
            state.read = result.request;
        } else if (event->input->x == 0x3f && state.read_finished && !state.published) {
            request.kind = DUNIT_TRANSFER_KIND_CLIPBOARD_OFFER;
            request.flags = request.preferred = DUNIT_TRANSFER_ACTION_COPY;
            request.data = reinterpret_cast<const uint8_t*>(outbound);
            request.data_len = sizeof(outbound) - 1;
            const int error = dunit_transfer_request_v1(session, &request, &result);
            if (error) return error;
            state.published = result.request;
        } else if (event->input->x == 0x43) {
            return state.read_finished && state.publish_finished ? 1 : -DUNIT_EIO;
        }
    }
    if (state.read && event->request == state.read) {
        if (event->kind == DUNIT_TRANSFER_KIND_OFFER) {
            if (state.received) return -DUNIT_EIO;
            state.received = event->transfer;
        } else if (event->kind == DUNIT_TRANSFER_KIND_DATA) {
            if (!state.received || event->transfer != state.received || event->files_len ||
                event->representations_len != 1) return -DUNIT_EIO;
            const auto& rep = event->representations[0];
            if (rep.mime_len != sizeof(DUNIT_TRANSFER_TEXT_MIME) - 1 ||
                memcmp(rep.mime, DUNIT_TRANSFER_TEXT_MIME, rep.mime_len) ||
                rep.data_len != sizeof(inbound) - 1 || memcmp(rep.data, inbound, rep.data_len)) {
                return -DUNIT_EIO;
            }
            request.kind = DUNIT_TRANSFER_KIND_COMPLETE;
            request.transfer = state.received;
            request.flags = DUNIT_TRANSFER_STATUS_OK;
            return dunit_transfer_request_v1(session, &request, &result);
        } else if (event->kind == DUNIT_TRANSFER_KIND_FINISHED) {
            if (event->transfer != state.received || event->arg0 != DUNIT_TRANSFER_STATUS_OK ||
                state.read_finished) return -DUNIT_EIO;
            state.read_finished = true;
            puts("[P4XCLIP] C++ read exact native UTF-8 and completed");
        } else if (event->kind == DUNIT_TRANSFER_KIND_RESULT && event->arg0 != DUNIT_TRANSFER_STATUS_OK) {
            return -DUNIT_EIO;
        }
    }
    if (state.published && event->kind == DUNIT_TRANSFER_KIND_RESULT && event->source &&
        event->request == state.published) {
        if (event->arg0 != DUNIT_TRANSFER_STATUS_OK || state.publish_finished) return -DUNIT_EIO;
        state.publish_finished = true;
        puts("[P4XCLIP] C++ UTF-8 publication durable");
    }
    return 0;
}
}

int main(int argc, char** argv, char** envp) {
    setvbuf(stdout, nullptr, _IONBF, 0);
    State state;
    const DunitUiCallbacksV1 callbacks{DUNIT_UI_ABI_VERSION, sizeof(callbacks), &state, build, update};
    const DunitTransfersV1 transfers{DUNIT_UI_ABI_VERSION, sizeof(transfers), callback};
    const DunitUiExtendedV1 extended{DUNIT_UI_ABI_VERSION, sizeof(extended), nullptr, nullptr, &transfers};
    puts("[P4XCLIP] C++ ready");
    const int result = dunit_ui_run_extended_v1(argc, argv, envp, 430, 175, &callbacks, &extended);
    if (result) printf("[P4XCLIP] FAIL C++ error %d\n", result);
    return result ? 2 : 0;
}
