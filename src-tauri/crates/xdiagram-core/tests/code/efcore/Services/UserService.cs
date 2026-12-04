public class UserService
{
    private readonly ShopContext _context;

    public User? ByEmail(string email) =>
        _context.Users.Where(u => u.Email == email).FirstOrDefault();

    public void Rename(int id, string nick) =>
        _context.Users.Where(u => u.Id == id).ExecuteUpdate(s => s.SetProperty(u => u.Nickname, nick));

    public void AddItem(OrderItem item)
    {
        _context.OrderItems.Add(item);
        _context.SaveChanges();
    }
}
