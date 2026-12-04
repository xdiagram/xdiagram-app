package shop;

public interface UserRepository extends JpaRepository<User, Long> {
    Optional<User> findByEmailIgnoreCase(String email);

    @Query("select u from User u where u.nickname = :nick")
    List<User> named(String nick);
}
