namespace Shop.Models;

public class User
{
    public int Id { get; set; }
    public string Email { get; set; } = "";
    [Column("nick")]
    public string? Nickname { get; set; }
    public ICollection<Order> Orders { get; set; } = new List<Order>();
}
