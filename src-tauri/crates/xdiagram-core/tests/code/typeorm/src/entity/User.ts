import { Entity, PrimaryGeneratedColumn, Column, OneToMany } from "typeorm";

@Entity("users")
export class User {
  @PrimaryGeneratedColumn()
  id: number;

  @Column({ unique: true })
  email: string;

  @Column({ name: "nick", nullable: true })
  nickname?: string;

  @OneToMany(() => Order, (o) => o.user)
  orders: Order[];
}
