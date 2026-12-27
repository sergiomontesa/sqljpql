package demo;
import javax.persistence.*;

@Entity
@Table(name = "ENVIOS")
public class Envios implements java.io.Serializable {
    @Id @Column(name = "ID")
    public long getId() { return 0; }

    @ManyToOne
    @JoinColumns({
        @JoinColumn(name = "PED", referencedColumnName = "PEDIDO_ID"),
        @JoinColumn(name = "LIN", referencedColumnName = "NUMERO") })
    public Lineas getLineas() { return null; }
}
