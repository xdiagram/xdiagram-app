@Injectable()
export class UsersService {
  constructor(@InjectRepository(User) private readonly users: Repository<User>, private dataSource: DataSource) {}

  find(email: string) {
    return this.users.findOne({ where: { email }, select: { nickname: true } });
  }

  rename(id: number, nickname: string) {
    return this.users.update({ id }, { nickname });
  }

  items() {
    return this.dataSource.getRepository(OrderItem).find({ where: { qty: 0 } });
  }

  remove(id: number) {
    return this.dataSource.manager.delete(OrderItem, { orderId: id });
  }
}
