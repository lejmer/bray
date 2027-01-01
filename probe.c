#define WIN32_LEAN_AND_MEAN
#include <winsock2.h>
#include <ws2tcpip.h>
#include <mswsock.h>
#include <windows.h>
#include <stdio.h>
#include <string.h>
#include <stdlib.h>
static double now(void){static LARGE_INTEGER f;LARGE_INTEGER t;if(!f.QuadPart)QueryPerformanceFrequency(&f);QueryPerformanceCounter(&t);return t.QuadPart*1e6/f.QuadPart;}
/* p: poll 0 once, P: poll until ready, e: SO_ERROR, s: SO_CONNECT_TIME, n: peer name, o: TCP_NODELAY */
static const char *names="cCDpPesnowrmuax";
static LPFN_CONNECTEX connect_ex;
static double longest;
static void step(char k,SOCKET s,int *unready){
  int v=0,l=4;
  if(k=='p'||k=='P'){WSAPOLLFD p={s,POLLWRNORM,0};int r=WSAPoll(&p,1,k=='p'?0:1000);if(r!=1)++*unready;}
  if(k=='e')getsockopt(s,SOL_SOCKET,SO_ERROR,(char*)&v,&l);
  if(k=='s'){getsockopt(s,SOL_SOCKET,SO_CONNECT_TIME,(char*)&v,&l);if(v==-1)*unready+=1000;}
  if(k=='n'){struct sockaddr_storage a;int n=sizeof a;getpeername(s,(struct sockaddr*)&a,&n);}
  if(k=='w')send(s,"x",1,0);
  if(k=='r'){char c;recv(s,&c,1,0);}
  if(k=='m'){struct sockaddr_storage a;int n=sizeof a;getsockname(s,(struct sockaddr*)&a,&n);}
  if(k=='u'&&setsockopt(s,SOL_SOCKET,SO_UPDATE_CONNECT_CONTEXT,0,0))*unready+=1000000;
  if(k=='o'){v=1;setsockopt(s,IPPROTO_TCP,TCP_NODELAY,(char*)&v,4);}
}
static SOCKET make(int family){SOCKET s=socket(family,SOCK_STREAM,0);u_long on=1;ioctlsocket(s,FIONBIO,&on);SetHandleInformation((HANDLE)s,HANDLE_FLAG_INHERIT,0);return s;}
static void run(const char *kind,SOCKET l,int port,const char *order,int rounds){
  double sum[128]={0};int slow[128]={0},unready=0;double whole=0;
  struct sockaddr_in to={0};to.sin_family=AF_INET;to.sin_port=htons((u_short)port);to.sin_addr.s_addr=htonl(INADDR_LOOPBACK);
  for(int i=0;i<rounds;i++){
    double b=now(),a=b;SOCKET s=make(AF_INET);
    for(const char*k=order;*k;k++){
      a=now();
      if(*k=='c')connect(s,(struct sockaddr*)&to,sizeof to);else if(*k=='C'||*k=='D'){
        struct sockaddr_in any={0};any.sin_family=AF_INET;bind(s,(void*)&any,sizeof any);
        OVERLAPPED*v=calloc(1,sizeof*v);v->hEvent=CreateEventW(0,1,0,0);
        if(!connect_ex(s,(struct sockaddr*)&to,sizeof to,0,0,0,v)&&WSAGetLastError()!=ERROR_IO_PENDING)unready+=1000000;
        if(*k=='C')WaitForSingleObject(v->hEvent,1000);else{WSAPOLLFD p={s,POLLWRNORM,0};WSAPoll(&p,1,1000);if(!HasOverlappedIoCompleted(v))unready++;WaitForSingleObject(v->hEvent,1000);}
        CloseHandle(v->hEvent);free(v);
      }else step(*k,s,&unready);
      double d=now()-a;sum[(int)*k]+=d;if(d>2000)slow[(int)*k]++;
    }
    a=now();SOCKET o;for(;;){o=accept(l,0,0);if(o!=INVALID_SOCKET)break;WSAPOLLFD p={l,POLLRDNORM,0};WSAPoll(&p,1,1000);}
    double d=now()-a;sum['a']+=d;if(d>2000)slow['a']++;
    a=now();closesocket(o);closesocket(s);d=now()-a;sum['x']+=d;if(d>2000)slow['x']++;
    whole+=now()-b;
  }
  printf("RESULT %-5s %-8s whole %6.0f |",kind,order,whole/rounds);
  for(const char*k=names;*k;k++)if(sum[(int)*k]>0)printf(" %c %.0f(%d)",*k,sum[(int)*k]/rounds,slow[(int)*k]);
  printf(" | unready %d\n",unready);fflush(stdout);
}
int main(void){
  WSADATA w;WSAStartup(0x202,&w);
  SOCKET v4=make(AF_INET),v6=make(AF_INET6);int off=0;setsockopt(v6,IPPROTO_IPV6,IPV6_V6ONLY,(char*)&off,4);
  struct sockaddr_in a={0};a.sin_family=AF_INET;struct sockaddr_in6 b={0};b.sin6_family=AF_INET6;
  bind(v4,(void*)&a,sizeof a);bind(v6,(void*)&b,sizeof b);listen(v4,SOMAXCONN);listen(v6,SOMAXCONN);
  int n=sizeof a,m=sizeof b;getsockname(v4,(void*)&a,&n);getsockname(v6,(void*)&b,&m);
  GUID g=WSAID_CONNECTEX;DWORD c;WSAIoctl(v4,SIO_GET_EXTENSION_FUNCTION_POINTER,&g,sizeof g,&connect_ex,sizeof connect_ex,&c,0,0);
  const char*orders[]={"csow","cpsow","cPsow","csesow"};
  for(int r=0;r<4;r++)for(int i=0;i<4;i++)run("v4",v4,ntohs(a.sin_port),orders[i],300);
  /* refused: a closed port. First without, then with the poll right after connect. */
  for(int with=0;with<2;with++)for(int i=0;i<3;i++){
    struct sockaddr_in to=a;to.sin_addr.s_addr=htonl(INADDR_LOOPBACK);to.sin_port=htons(1);
    SOCKET s=make(AF_INET);double b=now();int u=0,looks=0,v=0,sec=0,l=4;double first=0;
    connect(s,(void*)&to,sizeof to);if(with)step('p',s,&u);
    for(;;){double q=now();l=4;getsockopt(s,SOL_SOCKET,SO_CONNECT_TIME,(char*)&sec,&l);l=4;getsockopt(s,SOL_SOCKET,SO_ERROR,(char*)&v,&l);if(!looks++)first=now()-q;if(sec!=-1||v)break;WSAPOLLFD p={s,POLLWRNORM,0};WSAPoll(&p,1,1000);}
    printf("RESULT refused poll %d: seconds %d error %d looks %d first look %.0f us whole %.0f us\n",with,sec,v,looks,first,now()-b);closesocket(s);
  }
}
