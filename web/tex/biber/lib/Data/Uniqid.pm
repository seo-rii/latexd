# Takes the place of the module of the same name, which makes numbers from the time. Here the time
# does not pass during a run, and names of authors with the same number would be taken for one.
package Data::Uniqid;
use strict;
use Exporter "import";
our @EXPORT_OK = qw(suniqid uniqid luniqid);
our %EXPORT_TAGS = (all => \@EXPORT_OK);
my $last = 0;
sub suniqid { return "u" . ++$last }
sub uniqid { return "u" . ++$last }
sub luniqid { return "u" . ++$last }
1;
