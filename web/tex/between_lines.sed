# Changes the C code that web2c writes for TeX. The main loop tells the system when TeX has read a
# line of a file, and again when nothing of that line is left, unless TeX reads on at once. States
# are those of tex.web, section 303: 0 stands for a token list, and 17 means that the end of the
# line does not matter.
/^maincontrol ( void )/,/^}/{
  /^  integer t  ;/i\
  extern int latexd_continues ;\
  __attribute__((import_module("latexd"), import_name("checkpoint"))) void latexd_checkpoint ( int , int ) ;
  /^  if ( eqtb \[[0-9]*L\{0,1\} \]\.hh \.v\.RH != /i\
  if ( latexd_continues ) {\
    latexd_continues = 0 ;\
    goto lab60 ;\
  }
  s/^  lab60: getxtoken () ;/  lab60: {\
    static integer known ;\
    static boolean finished ;\
    instaterecord * where = \& curinput ;\
    integer level = inputptr ;\
    boolean fresh = line != known ;\
    boolean rest = ! fresh \&\& finished ;\
    while ( where ->statefield == 0 \&\& ( fresh || ! rest ) ) {\
      rest = rest || where ->locfield != -268435455L ;\
      where = \& inputstack [ -- level ] ;\
    }\
    rest = rest || ( where ->locfield <= where ->limitfield \&\& buffer [ where ->locfield ] != '%'\
      \&\& ( where ->locfield < where ->limitfield || where ->statefield != 17 ) ) ;\
    if ( fresh || ! rest ) {\
      known = line ;\
      finished = ! rest ;\
      if ( where ->namefield > 19 )\
      latexd_checkpoint ( fileno ( LATEXD_STREAM ( inputfile [ where ->indexfield ]) ) , ! rest ) ;\
    }\
  }\
  getxtoken () ;/
}
/^mainbody ( void )/,/^}/{
  s/^  mainbody_regmem.*/&\
  extern int latexd_continues ;\
  if ( latexd_continues ) goto lablatexd ;/
  s/^  maincontrol () ;/  lablatexd: maincontrol () ;/
}
