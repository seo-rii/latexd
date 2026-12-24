# tables.pl <directory>: writes the tables for `lib/Encode/ByTable.pm`, with the Encode of this Perl.
use strict;
use warnings;
use Encode;
use Encode::CN;
use Encode::JP;
use Encode::KR;
use Encode::TW;

my $numbers = sub { join ',', map { sprintf '%x', ord } split //, shift };
for my $name (Encode->encodings) {
  my $encoding = find_encoding($name);
  # Biber has the others in C, or they are made of these.
  next if ref $encoding ne 'Encode::XS' || $name =~ /^(ascii|ascii-ctrl|null|iso-8859-1|cp1252)$/;
  my %read;
  my @lines = '?' . unpack 'H*', $encoding->encode("\x{10fffd}");
  my @starts = ('');
  while (@starts) {
    my $start = shift @starts;
    for my $byte (0 .. 255) {
      my $bytes = $start . chr $byte;
      my $rest = $bytes;
      my $text = eval { $encoding->decode($rest, Encode::FB_CROAK) };
      next unless defined $text;
      if (length $rest) {
        push @starts, $bytes;
      } else {
        $read{$bytes} = $text;
      }
    }
  }
  my %write;
  for my $number (0 .. 0xd7ff, 0xe000 .. 0xffff, 0x20000 .. 0x2ffff) {
    my $text = chr $number;
    my $bytes = $encoding->encode($text, sub { '' });
    $write{$text} = $bytes if length $bytes;
  }
  for my $bytes (sort keys %read) {
    my $both = defined $write{$read{$bytes}} && $write{$read{$bytes}} eq $bytes;
    push @lines, ($both ? '=' : '<') . unpack('H*', $bytes) . ' ' . $numbers->($read{$bytes});
    delete $write{$read{$bytes}} if $both;
  }
  push @lines, map { '>' . unpack('H*', $write{$_}) . ' ' . $numbers->($_) } sort keys %write;
  open my $file, '>', "$ARGV[0]/$name" or die "$ARGV[0]/$name: $!\n";
  print $file map { "$_\n" } @lines;
  close $file or die;
}
