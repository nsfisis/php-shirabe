<?php declare(strict_types=1);

/*
 * This file is part of Composer.
 *
 * (c) Nils Adermann <naderman@naderman.de>
 *     Jordi Boggiano <j.boggiano@seld.be>
 *
 * For the full copyright and license information, please view the LICENSE
 * file that was distributed with this source code.
 */

namespace Composer;

use Composer\Package\RootPackageInterface;
use Composer\Util\Loop;
use Composer\Repository\RepositoryManager;
use Composer\Installer\InstallationManager;
use Composer\EventDispatcher\EventDispatcher;

/**
 * @author Jordi Boggiano <j.boggiano@seld.be>
 */
class PartialComposer
{
    /**
     * @var bool
     */
    private $global = false;

    /**
     * @var RootPackageInterface
     */
    private $package;

    /**
     * @var Loop
     */
    private $loop;

    /**
     * @var RepositoryManager
     */
    private $repositoryManager;

    /**
     * @var InstallationManager
     */
    private $installationManager;

    /**
     * @var Config
     */
    private $config;

    /**
     * @var EventDispatcher
     */
    private $eventDispatcher;

    public function setPackage(RootPackageInterface $package): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setPackage', [$package]); return; } /*</shirabe>*/
        $this->package = $package;
    }

    public function getPackage(): RootPackageInterface
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'getPackage', []); } /*</shirabe>*/
        return $this->package;
    }

    public function setConfig(Config $config): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setConfig', [$config]); return; } /*</shirabe>*/
        $this->config = $config;
    }

    public function getConfig(): Config
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'getConfig', []); } /*</shirabe>*/
        return $this->config;
    }

    public function setLoop(Loop $loop): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setLoop', [$loop]); return; } /*</shirabe>*/
        $this->loop = $loop;
    }

    public function getLoop(): Loop
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\LoopRegistry::loopFor($this, \Shirabe\DualClassRuntime::entityId($this), function () { return \Shirabe\DualClassRuntime::call($this, '__shirabe_loop_services', []); }); } /*</shirabe>*/
        return $this->loop;
    }

    public function setRepositoryManager(RepositoryManager $manager): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setRepositoryManager', [$manager]); return; } /*</shirabe>*/
        $this->repositoryManager = $manager;
    }

    public function getRepositoryManager(): RepositoryManager
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'getRepositoryManager', []); } /*</shirabe>*/
        return $this->repositoryManager;
    }

    public function setInstallationManager(InstallationManager $manager): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setInstallationManager', [$manager]); return; } /*</shirabe>*/
        $this->installationManager = $manager;
    }

    public function getInstallationManager(): InstallationManager
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'getInstallationManager', []); } /*</shirabe>*/
        return $this->installationManager;
    }

    public function setEventDispatcher(EventDispatcher $eventDispatcher): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setEventDispatcher', [$eventDispatcher]); return; } /*</shirabe>*/
        $this->eventDispatcher = $eventDispatcher;
    }

    public function getEventDispatcher(): EventDispatcher
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'getEventDispatcher', []); } /*</shirabe>*/
        return $this->eventDispatcher;
    }

    public function isGlobal(): bool
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::call($this, 'isGlobal', []); } /*</shirabe>*/
        return $this->global;
    }

    public function setGlobal(): void
    {/*<shirabe>*/if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::call($this, 'setGlobal', []); return; } /*</shirabe>*/
        $this->global = true;
    }
/*<shirabe>*/public function &__get($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::get($this, $name); } \Shirabe\DualClassRuntime::checkAccess($this, $name); $value = $this->$name; return $value; } public function __set($name, $value) { if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::set($this, $name, $value); return; } \Shirabe\DualClassRuntime::checkAccess($this, $name); $this->$name = $value; } public function __isset($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { return \Shirabe\DualClassRuntime::isset($this, $name); } return !\Shirabe\DualClassRuntime::declares($this, $name) && isset($this->$name); } public function __unset($name) { if (\Shirabe\DualClassRuntime::isProxy($this)) { \Shirabe\DualClassRuntime::unset($this, $name); return; } \Shirabe\DualClassRuntime::checkAccess($this, $name); unset($this->$name); } /*</shirabe>*/}
