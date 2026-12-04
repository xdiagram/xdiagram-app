<?php

namespace App\Service;

use App\Entity\Order;
use App\Repository\UserRepository;
use Doctrine\ORM\EntityManagerInterface;

final class Checkout
{
    public function __construct(private UserRepository $users, private EntityManagerInterface $em)
    {
    }

    public function place(string $email, string $total): Order
    {
        $user = $this->users->findOneBy(['email' => $email]);
        $order = new Order();
        $order->setTotal($total);
        $order->setStatus('new');
        $this->em->persist($order);
        $this->em->flush();
        return $order;
    }

    public function paid(): array
    {
        return $this->em->getRepository(Order::class)->findBy(['status' => 'paid'], ['total' => 'DESC']);
    }

    public function ship(int $id): void
    {
        $this->em->createQueryBuilder()->update(Order::class, 'o')->set('o.status', ':s')->getQuery()->execute();
        $this->em->getConnection()->executeStatement(<<<SQL
            DELETE FROM order_items
            WHERE order_id = :id
            SQL, ['id' => $id]);
    }
}
