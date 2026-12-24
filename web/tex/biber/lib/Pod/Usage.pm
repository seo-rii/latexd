# Takes the place of the module of the same name, which prints the manual of Biber.
package Pod::Usage;
use strict;
use Exporter "import";
our @EXPORT = qw(pod2usage);
sub pod2usage { die "wrong arguments\n" }
1;
