#include <unistd.h>
int main(void){static const char marker[]="DYNAMIC_ROLE_MUST_NOT_RUN\n"; (void)write(1,marker,sizeof marker-1);return 1;}
