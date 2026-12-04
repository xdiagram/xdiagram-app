package shop;

@Service
public class OrderService {
    private final UserRepository users;
    private final EntityManager em;

    public OrderService(UserRepository users, EntityManager em) {
        this.users = users;
        this.em = em;
    }

    public Order load(long id) {
        return em.find(Order.class, id);
    }

    public void rename(String email, String nick) {
        users.findByEmailIgnoreCase(email).ifPresent(u -> users.save(u));
    }
}
