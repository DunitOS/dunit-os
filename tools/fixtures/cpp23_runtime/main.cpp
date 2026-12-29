#include <bit>
#include <expected>
#include <cstdint>
#include <cstdio>
#include <utility>
static_assert(__cplusplus >= 202302L);
enum class Mode:int{answer=7};
constexpr int branch(int n){if consteval{return n+1;}else{return n+2;}}
static_assert(branch(41)==42);
static_assert(std::byteswap(std::uint16_t{0x1234})==0x3412);
static_assert(std::to_underlying(Mode::answer)==7);
std::expected<int,int> parse(bool ok){if(ok)return 17;return std::unexpected(4);}
int main(int argc,char**){
    auto a=parse(argc==1);auto b=parse(false);
    if(!a||*a!=17||b||b.error()!=4||branch(*a)!=19)return 1;
    std::printf("CPP23 language=%d expected=%d byteswap=%x enum=%d\n",branch(*a),*a,unsigned(std::byteswap(std::uint16_t{0x1234})),std::to_underlying(Mode::answer));
    return 0;
}
