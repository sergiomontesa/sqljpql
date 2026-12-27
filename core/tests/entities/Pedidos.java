package demo;
import java.util.Set;
import javax.persistence.*;

@Entity
@Table(name = "PEDIDOS")
public class Pedidos implements java.io.Serializable {
    @Id
    @Column(name = "ID")
    public long getId() { return 0; }

    @ManyToOne(fetch = FetchType.LAZY)
    @JoinColumn(name = "CLIENTE_ID", nullable = false)
    public Clientes getClientes() { return null; }

    @OneToMany(fetch = FetchType.LAZY, mappedBy = "pedidos")
    public Set<Lineas> getLineases() { return null; }
}
