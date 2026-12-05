<?php

namespace Subscriber;

use Composer\EventDispatcher\Event;

class PayloadEvent extends Event
{
    /** @var string */
    public $payload;

    public function __construct(string $name, string $payload)
    {
        parent::__construct($name, ['first-argument'], ['custom-flag' => true]);
        $this->payload = $payload;
    }
}
