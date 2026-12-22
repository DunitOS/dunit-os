#include "frame.h"

#include <stdio.h>

using namespace runtime_posix;

int main()
{
    Nonce nonce{0, 0x7f, 0, 255, 0, 'W', ',', 0x80};
    const auto input = request(nonce);
    const auto reply = sorted_reply(input);
    if (!reply || !valid_reply(*reply, nonce) ||
        reply->substr(nonce.size()) != "6,8,9,15") {
        puts("canonical binary-correlated reply failed");
        return 1;
    }

    auto wrong_nonce = nonce;
    ++wrong_nonce[1];
    if (valid_reply(*reply, wrong_nonce) || valid_reply(*reply + "0", nonce) ||
        valid_reply(reply->substr(0, reply->size() - 1), nonce)) {
        puts("incorrect reply or correlation accepted");
        return 1;
    }

    const auto prefix = input.substr(0, nonce.size());
    const std::string_view malformed[] = {
        "", "2.25,1.5,3.75", "2.25,1.5,3.75,2,", "2.25,1.5,3.75,2,4",
        "2.25,1.5,,2", "2.25,1.5,nan,2", "2.25,1.5,inf,2", "2.25,-1.5,3.75,2",
        "2.25,1.50x,3.75,2", "2.25,1.5,3.76,2", "2.25,1.5,25.25,2",
        "2.25,1.5,3.75,2e0", "2.25,1.5,3.75,2x",
    };
    for (const auto fields : malformed)
        if (sorted_reply(prefix + std::string(fields))) {
            puts("malformed request accepted");
            return 1;
        }
    if (sorted_reply(prefix + std::string(max_frame, '0'))) {
        puts("oversized request accepted");
        return 1;
    }
    return 0;
}
