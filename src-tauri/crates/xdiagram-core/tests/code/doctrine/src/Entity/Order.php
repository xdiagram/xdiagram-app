<?php

namespace App\Entity;

use Doctrine\ORM\Mapping as ORM;

/**
 * @ORM\Entity
 * @ORM\Table(name="orders")
 */
class Order
{
    /** @ORM\Id @ORM\Column(type="integer") */
    private $id;

    /** @ORM\ManyToOne(targetEntity="User", inversedBy="orders") */
    private $user;

    /** @ORM\Column(type="decimal") */
    private $total;

    /** @ORM\Column(type="string") */
    private $status;
}
