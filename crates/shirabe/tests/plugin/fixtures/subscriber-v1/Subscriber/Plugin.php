<?php

namespace Subscriber;

use Composer\Composer;
use Composer\EventDispatcher\EventSubscriberInterface;
use Composer\IO\IOInterface;
use Composer\Plugin\PluginInterface;

class Plugin implements PluginInterface, EventSubscriberInterface
{
    public $version = 'subscriber-v1';

    /** @var Composer */
    private $composer;

    /** @var IOInterface */
    private $io;

    /** @var PayloadEvent|null */
    private $dispatched;

    public function activate(Composer $composer, IOInterface $io)
    {
        $this->composer = $composer;
        $this->io = $io;
        $io->write('activate subscriber-v1');
    }

    public function deactivate(Composer $composer, IOInterface $io) {}

    public function uninstall(Composer $composer, IOInterface $io) {}

    public static function getSubscribedEvents()
    {
        return [
            'post-install-cmd' => 'onPostInstall',
            'shirabe-priority-event' => [['early', 10], ['late', -10]],
            'shirabe-false-event' => ['returnsFalse', 0],
            'shirabe-reentrant-event' => 'dispatchesNested',
            'shirabe-dispatching-event' => 'dispatchesPayloadEvent',
            'shirabe-payload-event' => [['stopsPayloadEvent', 10], ['afterStopped', -10]],
            'shirabe-config-property-event' => 'touchesConfigProperty',
        ];
    }

    public function onPostInstall($event)
    {
        $this->io->write('subscriber saw ' . $event->getName());
    }

    public function early($event)
    {
        $this->io->write('early listener');
    }

    public function late($event)
    {
        $this->io->write('late listener');
    }

    public function returnsFalse($event)
    {
        $this->io->write('failing listener');

        return false;
    }

    public function dispatchesNested($event)
    {
        $result = $this->composer->getEventDispatcher()->dispatch('shirabe-unrelated-event');
        $this->io->write('nested dispatch returned ' . var_export($result, true));
    }

    public function dispatchesPayloadEvent($event)
    {
        $this->dispatched = new PayloadEvent('shirabe-payload-event', 'the payload');
        $result = $this->composer->getEventDispatcher()->dispatch(null, $this->dispatched);
        $this->io->write(
            'payload dispatch returned ' . var_export($result, true) . ' stopped='
                . var_export($this->dispatched->isPropagationStopped(), true),
        );
    }

    public function stopsPayloadEvent($event)
    {
        $this->io->write(
            'payload listener same='
                . var_export($event === $this->dispatched, true)
                . ' payload='
                . $event->payload
                . ' arguments='
                . json_encode($event->getArguments())
                . ' flags='
                . json_encode($event->getFlags()),
        );
        $event->stopPropagation();
    }

    public function touchesConfigProperty($event)
    {
        $config = $this->composer->getConfig();
        $before = (function () {
            return $this->config['process-timeout'];
        })->call($config);
        (function () {
            $this->config['process-timeout'] = 1234;
        })->call($config);
        $this->composer->getEventDispatcher()->dispatch('shirabe-unrelated-event');
        $this->io->write(
            'config property before='
                . var_export($before, true)
                . ' after='
                . var_export($config->get('process-timeout'), true)
                . ' isset='
                . var_export(
                    (function () {
                        return isset($this->baseDir);
                    })->call($config),
                    true,
                ),
        );
    }

    public function afterStopped($event)
    {
        $this->io->write('listener after stopPropagation ran');
    }
}
