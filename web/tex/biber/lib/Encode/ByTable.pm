# The encodings that are tables in C elsewhere. Those of Chinese, Japanese and Korean are larger than
# everything else in Biber together, so `tables.pl` puts each one into a file.
package Encode::ByTable;
use strict;
use warnings;
use Encode ();
use parent 'Encode::Encoding';

sub import {
  my ($class, @names) = @_;
  $class->Define($_) for @names;
}

# Lines are a sign, the bytes and the characters. The sign is `=` for both directions, `<` for reading
# only and `>` for writing only. The bytes after `?` stand for characters that the encoding does not have.
sub tables {
  my $self = shift;
  return $self if $self->{read};
  my ($file) = grep { -e } map { "$_/Encode/tables/$self->{Name}" } @INC;
  open(my $lines, '<:raw', $file) or die "cannot read the table of $self->{Name}: $!\n";
  # Whoever reads a whole file at once has changed it.
  local $/ = "\n";
  my (%read, %write, %starts);
  my ($longest, $widest, $same) = (1, 1, '');
  while (my $line = <$lines>) {
    chomp $line;
    my $sign = substr($line, 0, 1);
    my ($bytes, $text) = split / /, substr($line, 1);
    $bytes = pack 'H*', $bytes;
    if ($sign eq '?') {
      $self->{unknown} = $bytes;
      next;
    }
    $text = join '', map { chr hex } split /,/, $text;
    if ($sign ne '>') {
      $read{$bytes} = $text;
      $longest = length $bytes if length $bytes > $longest;
      $starts{substr $bytes, 0, $_} = 1 for 1 .. length($bytes) - 1;
      $same .= sprintf '\x%02x', ord $bytes if $bytes eq $text && ord $bytes < 128;
    }
    if ($sign ne '<') {
      $write{$text} = $bytes;
      $widest = length $text if length $text > $widest;
    }
  }
  @$self{qw(read write starts longest widest)} = (\%read, \%write, \%starts, $longest, $widest);
  # Text in Latin letters is the same in most of them.
  $self->{same} = $same eq '' ? qr/(?!)/ : qr/[$same]+/;
  return $self;
}

sub decode {
  my ($self, undef, $check) = @_;
  return undef unless defined $_[1];
  $check //= 0;
  my ($read, $starts, $longest, $same) = @{$self->tables}{qw(read starts longest same)};
  my $bytes = $_[1];
  utf8::downgrade($bytes);
  my $flags = ref $check ? Encode::LEAVE_SRC() : $check;
  my ($text, $at, $end) = ('', 0, length $bytes);
  CHARACTER: while ($at < $end) {
    pos($bytes) = $at;
    if ($bytes =~ /\G($same)/g) {
      $text .= $1;
      $at = pos $bytes;
      next;
    }
    for my $length (1 .. $longest) {
      last if $at + $length > $end;
      my $found = $read->{substr $bytes, $at, $length};
      if (defined $found) {
        $text .= $found;
        $at += $length;
        next CHARACTER;
      }
    }
    last if $starts->{substr $bytes, $at};
    my $byte = ord substr $bytes, $at, 1;
    my $problem = sprintf '%s "\x%02X" does not map to Unicode', $self->{Name}, $byte;
    Carp::croak($problem) if $flags & Encode::DIE_ON_ERR();
    warn "$problem\n" if $flags & Encode::WARN_ON_ERR();
    last if $flags & Encode::RETURN_ON_ERR();
    $text .= ref $check ? $check->($byte) : $flags & Encode::PERLQQ() ? sprintf('\x%02X', $byte) : "\x{FFFD}";
    $at += 1;
  }
  $_[1] = substr $bytes, $at if $flags && !($flags & Encode::LEAVE_SRC());
  utf8::upgrade($text);
  return $text;
}

sub encode {
  my ($self, undef, $check) = @_;
  return undef unless defined $_[1];
  $check //= 0;
  my ($write, $widest, $same) = @{$self->tables}{qw(write widest same)};
  my $text = $_[1];
  my $flags = ref $check ? Encode::LEAVE_SRC() : $check;
  # A buffer of a file can end within a character.
  my $partial = '';
  if ($flags & Encode::STOP_AT_PARTIAL() && utf8::is_utf8($text)) {
    Encode::_utf8_off($text);
    $partial = $1 if $text =~ s/([\xc0-\xdf]|[\xe0-\xef][\x80-\xbf]?|[\xf0-\xf7][\x80-\xbf]{0,2})\z//;
    Encode::_utf8_on($_) for $text, $partial;
  }
  my ($bytes, $at, $end) = ('', 0, length $text);
  while ($at < $end) {
    pos($text) = $at;
    if ($text =~ /\G($same)/g) {
      $bytes .= $1;
      $at = pos $text;
      next;
    }
    my $width = $widest;
    $width -= 1 while $width > 1 && !defined $write->{substr $text, $at, $width};
    my $found = $write->{substr $text, $at, $width};
    if (!defined $found) {
      my $number = ord substr $text, $at, 1;
      my $problem = sprintf '"\x{%04x}" does not map to %s', $number, $self->{Name};
      Carp::croak($problem) if $flags & Encode::DIE_ON_ERR();
      warn "$problem\n" if $flags & Encode::WARN_ON_ERR();
      last if $flags & Encode::RETURN_ON_ERR();
      $found = ref $check ? $check->($number)
        : $flags & Encode::PERLQQ() ? sprintf('\x{%04x}', $number)
        : $flags & Encode::HTMLCREF() ? "&#$number;"
        : $flags & Encode::XMLCREF() ? sprintf('&#x%x;', $number)
        : $self->{unknown};
    }
    $bytes .= $found;
    $at += $width;
  }
  $_[1] = $at < $end ? substr($text, $at) . $partial : $partial if $flags && !($flags & Encode::LEAVE_SRC());
  utf8::downgrade($bytes, 1);
  return $bytes;
}

require Carp;
1;
