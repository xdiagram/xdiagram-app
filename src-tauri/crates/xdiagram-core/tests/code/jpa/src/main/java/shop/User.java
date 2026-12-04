package shop;

import jakarta.persistence.*;

@Entity
@Table(name = "users")
public class User {
    @Id
    @GeneratedValue
    private Long id;

    @Column(nullable = false, unique = true)
    private String email;

    @Column(name = "nick")
    private String nickname;

    @OneToMany(mappedBy = "user")
    private List<Order> orders;

    @Transient
    private String display;

    public String getEmail() {
        return email;
    }
}
