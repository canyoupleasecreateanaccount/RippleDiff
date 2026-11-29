class Base:
    def price(self):
        return 1

    def describe(self):
        return self.price()


class Child(Base):
    def price(self):
        return 2


def run():
    return Child().describe()
