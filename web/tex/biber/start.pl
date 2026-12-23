# Loads what biber needs for every document. Runs start behind this.
BEGIN {
  @INC = ("/perl/lib");
  $0 = "biber";
}
no warnings;
use Biber;
use Biber::Utils;
use Biber::Annotation;
use Biber::DataModel;
use Biber::Entries;
use Biber::Entry;
use Biber::Entry::Name;
use Biber::Entry::Names;
use Biber::Output::base;
use Biber::Sections;
use Biber::Section;
# Modules of Biber that ask for the data model of the document when they are loaded are not here.
use Carp;
use Data::Dump;
use Digest::MD5;
use Encode;
use File::Slurper;
use File::Spec;
use Getopt::Long;
use IPC::Cmd;
use IPC::Run3;
use List::AllUtils;
use Log::Log4perl;
use Log::Log4perl::Level;
use Pod::Usage;
use POSIX;
use Text::BibTeX;
use Unicode::Collate::Locale;
use Unicode::GCString;
use Text::BibTeX::Name;
use Text::BibTeX::NameFormat;
use Text::Wrap;
use URI;
use Unicode::Normalize;
use Unicode::UCD;
use XML::LibXML;
use XML::LibXML::Simple;

package main;
$SIG{__DIE__} = $SIG{__WARN__} = "DEFAULT";
do "/perl/biber";
die $@ if $@;
