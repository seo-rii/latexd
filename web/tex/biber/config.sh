# Changes the configuration of Perl from that of this machine to that of WebAssembly with WASI.
# Functions that WASI does not have.
for name in alarm backtrace chown chroot ctermid cuserid dladdr dlerror dlopen dup3 eaccess endgrent \
  endpwent fchdir fchmod fchmodat fchown finitel flock fstatfs fstatvfs futimes \
  gai_strerror getaddrinfo getgrent getitimer getlogin getmntent getnameinfo getpgid getpgrp \
  getppid getpwent getspnam hasmntopt isinf isinfl isnan isnanl j0l killpg lchown lockf madvise \
  mkdtemp mkfifo mkostemp mkstemp mkstemps mmap mprotect msgctl msgget msgrcv msgsnd msync \
  munmap nice pause pipe2 prctl pthread_atfork pthread_attr_setscope qgcvt recvmsg semctl \
  semget semop sendmsg setegid seteuid setgrent setitimer setpgid setpgrp setpwent setregid \
  setresgid setresuid setreuid setsid shmat shmctl shmdt shmget sigaction sigprocmask sockatmark \
  socket statvfs strtoq strtouq syscall system tcgetpgrp tcsetpgrp times tzname ualarm \
  wait4 \
  poll endhent endnent endpent endsent getgrps gethbyaddr gethbyname gethent gethname gethostprotos getnbyaddr \
  getnbyname getnent getnetprotos getpagsz getpbyname getpbynumber getpent getprior getprotoprotos getsbyname \
  getsbyport getsent getservprotos sethent setnent setpent setprior setsent setgrps sockpair \
  fcntl_can_lock flockproto msg msg_ctrunc msg_dontroute msg_oob msg_peek msg_proxy sem semctl_semid_ds semctl_semun \
  shm shmatprototype scm_rights ip_mreq ip_mreq_source ipv6_mreq grpasswd passwd group pwgecos pwpasswd pwage pwchange pwclass \
  pwcomment pwexpire pwquota sitearch statfs_f_flags statfs_s statblks sigsetjmp siginfo_si_addr siginfo_si_band \
  siginfo_si_errno siginfo_si_fd siginfo_si_pid siginfo_si_status siginfo_si_uid siginfo_si_value open3 \
  procselfexe prctl_set_name gnulibc ndbm ndbm_h_uses_prototypes gdbm_ndbm_h_uses_prototypes dbminitproto \
  inetaton inetntop inetpton lc_monetary_2008 syscallproto thread_local usleepproto sbrkproto \
  cmsghdr_s msghdr_s sockatmarkproto newlocale uselocale freelocale duplocale querylocale nl_langinfo_l \
  getpwnam getpwuid getgrnam getgrgid getpwnam_r getpwuid_r getgrnam_r getgrgid_r setruid setrgid \
  backtrace getenv_preserves_other_thread dirfd; do
  eval "d_$name=undef"
done
# Headers that WASI does not have, or that only declare what is missing.
for name in poll syspoll crypt db dbm dlfcn execinfo gdbm gdbm_ndbm grp mntent ndbm netdb pwd quadmath shadow syslog sysmount \
  sysstatfs sysstatvfs syssyscall sysvfs syswait termios pthread sysresrc sysmman netinettcp sysun; do
  eval "i_$name=undef"
done
i_fcntl=define
archname=wasm32-wasi osname=wasi osvers=1 cc=clang ccflags= myuname= myhostname=localhost cf_email= perladmin=
longsize=4 ptrsize=4 sizesize=4 byteorder=12345678 use64bitall=undef use64bitint=define
ivtype='long long' uvtype='unsigned long long' i64type='long long' u64type='unsigned long long'
quadtype='long long' uquadtype='unsigned long long' quadkind=3
ivdformat='"lld"' uvuformat='"llu"' uvoformat='"llo"' uvxformat='"llx"' uvXUformat='"llX"'
sPRId64='"lld"' sPRIi64='"lli"' sPRIo64='"llo"' sPRIu64='"llu"' sPRIx64='"llx"' sPRIXU64='"llX"'
longdblkind=1 longdblmantbits=112 d_longdbl=undef d_ldbl_dig=undef
privlib=/perl/lib privlibexp=/perl/lib archlib=/perl/lib archlibexp=/perl/lib d_archlib=define
sitelib= sitelibexp= sitelib_stem= sitearch= sitearchexp= vendorlib= vendorlibexp= vendorlib_stem= vendorarch= vendorarchexp=
bin=/bin binexp=/bin scriptdir=/bin scriptdirexp=/bin sh=/bin/sh perlpath=/bin/perl startperl='#!/bin/perl'
static_ext= dynamic_ext= extensions=
