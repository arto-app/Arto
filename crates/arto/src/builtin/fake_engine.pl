#!/usr/bin/env perl
# An engine for the tests of the manager: it upper-cases every text and
# prefixes it with the device it was initialized on. A text saying "gpu"
# fails as a device failure, and one saying "die" ends the process a second
# later, and one saying "hang" is never answered, unless the device is the
# processor; one saying "bad" is a text it cannot answer, and one saying
# "slow" takes a couple of seconds. With FLOOR
# set, this processor is below what it needs; with SLOW set, it takes a
# while to start; with CHATLESS set, it translates but does not chat; with
# NOGPU set, it starts on the processor only; with DIES set, it ends a
# second into starting; with LENIENT set, no text fails, and "gpu" takes
# as long as "slow".
use strict;
use warnings;
use JSON::PP;

binmode STDIN;
binmode STDOUT;
$| = 1;

my $json   = JSON::PP->new->utf8->canonical;
my $device = 'auto';
my $floor  = FLOOR;
my $slow   = SLOW;
my $chatless = CHATLESS;
my $nogpu  = NOGPU;
my $dies   = DIES;
my $lenient = LENIENT;

sub reply {
    my ($message) = @_;
    my $body = $json->encode($message);
    print "Content-Length: " . length($body) . "\r\n\r\n" . $body;
}

sub answer {
    my ($text) = @_;
    if ($text eq 'bad') {
        return { error => { code => -32022, message => 'nothing came out' } };
    }
    return { text => "$device:" . uc($text) };
}

while (1) {
    my $length;
    while (my $line = <STDIN>) {
        $line =~ s/\r?\n\z//;
        last if $line eq '';
        $length = $1 if $line =~ /^Content-Length:\s*(\d+)/i;
    }
    last unless defined $length;
    my $body = '';
    while (length($body) < $length) {
        my $got = read(STDIN, $body, $length - length($body), length($body));
        last unless $got;
    }
    my $message = $json->decode($body);
    my $method  = $message->{method} // '';
    my $id      = $message->{id};
    if ($method eq 'initialize') {
        sleep 30 if $slow;
        if ($dies) {
            sleep 1;
            exit 1;
        }
        $device = $message->{params}{device} // 'auto';
        if ($floor) {
            reply({ jsonrpc => '2.0', id => $id,
                error => { code => -32024, message => 'this processor lacks dotprod' } });
            next;
        }
        if ($nogpu && $device ne 'cpu') {
            reply({ jsonrpc => '2.0', id => $id,
                error => { code => -32021, message => 'no device can run the model' } });
            next;
        }
        reply({ jsonrpc => '2.0', id => $id, result => {
            engine => { name => 'fake', version => '1.0.0', backend => 'cpu' },
            capabilities => { translate => JSON::PP::true,
                chat => ($chatless ? JSON::PP::false : JSON::PP::true),
                concurrency => 2, progress => JSON::PP::false, modelFile => 'required' },
            devices => [],
        } });
    }
    elsif ($method eq 'engine/translate' || $method eq 'engine/chat') {
        my @texts = @{ $message->{params}{texts} // [] };
        sleep 2 if grep { $_ eq 'slow' or ($lenient and $_ eq 'gpu') } @texts;
        if ($device ne 'cpu' and not $lenient) {
            next if grep { $_ eq 'hang' } @texts;
            if (grep { $_ eq 'die' } @texts) {
                sleep 1;
                exit 1;
            }
            if (grep { $_ eq 'gpu' } @texts) {
                reply({ jsonrpc => '2.0', id => $id,
                    error => { code => -32021, message => 'the GPU went away' } });
                next;
            }
        }
        reply({ jsonrpc => '2.0', id => $id, result => { texts => [ map { answer($_) } @texts ] } });
    }
    elsif ($method eq 'exit') {
        exit 0;
    }
}
