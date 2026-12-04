import { Entity, PrimaryColumn, Column } from "typeorm";

@Entity()
export class OrderItem {
  @PrimaryColumn({ name: "order_id" }) orderId: number;
  @Column() sku: string;
  @Column("int") qty: number;
}
