# Takes the place of the module of the same name. There are no other programs here.
package IPC::Run3;
use strict;
use Exporter "import";
our @EXPORT = qw(run3);
sub run3 { $? = -1; return 1 }
1;
